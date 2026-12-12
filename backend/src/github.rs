//! Sign in with GitHub (OAuth web application flow).
//!
//! 1. `GET /api/auth/github` sets a short-lived `state` cookie and redirects
//!    to GitHub's authorize page.
//! 2. GitHub redirects back to `GET /api/auth/github/callback?code&state`.
//!    We check `state` against the cookie, trade the code for a GitHub token
//!    and read the account with it.
//! 3. If the account belongs to a Memo user, we keep the GitHub token (to
//!    list and fetch their repos), create a Memo session and redirect to
//!    `/#token=...`, which the PWA stores. Otherwise `/#auth_error=...`.
//!
//! Works with a GitHub App (recommended: read-only access to the repos picked
//! when installing it, tokens that expire and are refreshed here) or an OAuth
//! app (the `repo` scope: every repo, read and write, no expiry).

use axum::Router;
use axum::extract::{Query, State};
use axum::http::header::{COOKIE, LOCATION, SET_COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, Duration, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::auth;
use crate::error::AppError;
use crate::state::AppState;

const STATE_COOKIE: &str = "memo_oauth_state";
const COOKIE_PATH: &str = "/api/auth/github";
const STATE_MAX_AGE_SECS: u32 = 600;

/// OAuth app credentials, from <https://github.com/settings/developers>.
pub struct GitHubOAuth {
    pub client_id: String,
    pub client_secret: String,
    /// For a GitHub App: its URL name, to link to the page where the user
    /// picks which repos it can read.
    pub app_slug: Option<String>,
    http: reqwest::Client,
    /// Refresh tokens are single-use: refresh one user at a time.
    refresh_lock: tokio::sync::Mutex<()>,
}

impl GitHubOAuth {
    pub fn new(
        client_id: String,
        client_secret: String,
        app_slug: Option<String>,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            client_id,
            client_secret,
            app_slug,
            refresh_lock: Default::default(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .user_agent("memo-server")
                .build()?,
        })
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/auth/github", get(start))
        .route("/auth/github/callback", get(callback))
}

/// A redirect into the PWA with `#key=value` in the fragment, which never
/// reaches a server log.
fn back_to_app(key: &str, value: &str, secure: bool) -> Response {
    let mut res = (
        StatusCode::SEE_OTHER,
        [(LOCATION, format!("/#{key}={value}"))],
    )
        .into_response();
    res.headers_mut()
        .insert(SET_COOKIE, state_cookie("", 0, secure));
    res
}

fn error(code: &str, secure: bool) -> Response {
    back_to_app("auth_error", code, secure)
}

/// HTTPS as seen by the browser: directly, or through Caddy.
fn is_secure(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("https"))
}

fn state_cookie(value: &str, max_age: u32, secure: bool) -> HeaderValue {
    let secure = if secure { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{STATE_COOKIE}={value}; Path={COOKIE_PATH}; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}"
    ))
    .expect("cookie is ASCII")
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

fn authorize_url(client_id: &str, state: &str) -> String {
    // `repo` lets an OAuth app read private repos (it can't ask for less); a
    // GitHub App ignores scopes and has the permissions set on the app. The
    // redirect URI is left out so GitHub uses the app's registered callback.
    let mut url = reqwest::Url::parse("https://github.com/login/oauth/authorize").unwrap();
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("scope", "repo")
        .append_pair("state", state)
        .append_pair("allow_signup", "false");
    url.into()
}

async fn start(State(state): State<AppState>, parts: Parts) -> Response {
    let secure = is_secure(&parts.headers);
    let Some(gh) = &state.github else {
        return error("not_configured", secure);
    };
    let nonce = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let mut res = (
        StatusCode::SEE_OTHER,
        [(LOCATION, authorize_url(&gh.client_id, &nonce))],
    )
        .into_response();
    res.headers_mut()
        .insert(SET_COOKIE, state_cookie(&nonce, STATE_MAX_AGE_SECS, secure));
    res
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    /// Set by GitHub when the user cancels (`access_denied`).
    error: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    /// GitHub Apps with expiring tokens only.
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    error: Option<String>,
}

/// GitHub's token endpoint answered with an OAuth error (e.g.
/// `bad_refresh_token`), as opposed to being unreachable.
#[derive(Debug, thiserror::Error)]
#[error("GitHub refused the token request: {0}")]
struct TokenRefused(String);

/// A GitHub token and, if it expires, how to renew it.
struct Tokens {
    access: String,
    refresh: Option<String>,
    expires_at: Option<DateTime<Utc>>,
}

impl TryFrom<TokenResponse> for Tokens {
    type Error = anyhow::Error;
    fn try_from(t: TokenResponse) -> anyhow::Result<Self> {
        let access = t
            .access_token
            .ok_or_else(|| TokenRefused(t.error.unwrap_or_else(|| "no access token".into())))?;
        Ok(Self {
            access,
            refresh: t.refresh_token,
            expires_at: t.expires_in.map(|s| Utc::now() + Duration::seconds(s)),
        })
    }
}

#[derive(Deserialize)]
struct GitHubUser {
    id: i64,
    login: String,
}

async fn callback(
    State(state): State<AppState>,
    Query(q): Query<CallbackQuery>,
    parts: Parts,
) -> Response {
    let secure = is_secure(&parts.headers);
    let Some(gh) = &state.github else {
        return error("not_configured", secure);
    };
    if q.error.is_some() {
        return error("cancelled", secure);
    }
    let expected = cookie(&parts.headers, STATE_COOKIE).filter(|v| !v.is_empty());
    let (Some(code), Some(got)) = (q.code, q.state) else {
        return error("invalid_request", secure);
    };
    if expected != Some(got.as_str()) {
        return error("state_mismatch", secure);
    }

    let (account, tokens) = match fetch_account(gh, &code).await {
        Ok(found) => found,
        Err(e) => {
            tracing::warn!("GitHub sign-in failed: {e:#}");
            return error("github_failed", secure);
        }
    };

    match sign_in(&state, &account, &tokens).await {
        Ok(Some(token)) => back_to_app("token", &token, secure),
        Ok(None) => {
            tracing::info!(
                "GitHub user {} ({}) is not a Memo user",
                account.login,
                account.id
            );
            error("not_allowed", secure)
        }
        Err(e) => {
            tracing::error!("GitHub sign-in: {e:#}");
            error("server_error", secure)
        }
    }
}

async fn fetch_account(gh: &GitHubOAuth, code: &str) -> anyhow::Result<(GitHubUser, Tokens)> {
    let tokens: Tokens = token_request(
        gh,
        serde_json::json!({
            "client_id": gh.client_id,
            "client_secret": gh.client_secret,
            "code": code,
        }),
    )
    .await?;
    let account = gh.get(&tokens.access, "/user").await?;
    Ok((account, tokens))
}

async fn token_request(gh: &GitHubOAuth, body: serde_json::Value) -> anyhow::Result<Tokens> {
    let response: TokenResponse = gh
        .http
        .post("https://github.com/login/oauth/access_token")
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    response.try_into()
}

impl GitHubOAuth {
    /// `GET https://api.github.com{path}` as the user.
    async fn get<T: DeserializeOwned>(&self, token: &str, path: &str) -> anyhow::Result<T> {
        self.get_response(token, path)
            .await?
            .error_for_status()?
            .json()
            .await
            .map_err(Into::into)
    }

    async fn get_response(&self, token: &str, path: &str) -> reqwest::Result<reqwest::Response> {
        self.http
            .get(format!("https://api.github.com{path}"))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .bearer_auth(token)
            .send()
            .await
    }
}

/// The Memo user for this GitHub account, if any, and a new session for it.
async fn sign_in(
    state: &AppState,
    account: &GitHubUser,
    tokens: &Tokens,
) -> anyhow::Result<Option<String>> {
    let Some(id) = find_user(&state.db, account).await? else {
        return Ok(None);
    };
    save_tokens(&state.db, id, tokens).await?;
    Ok(Some(auth::create_session(&state.db, id).await?))
}

async fn save_tokens(db: &SqlitePool, user_id: i64, tokens: &Tokens) -> anyhow::Result<()> {
    sqlx::query(
        r#"UPDATE users SET github_token = ?, github_refresh_token = ?,
                            github_token_expires_at = ?
           WHERE id = ?"#,
    )
    .bind(&tokens.access)
    .bind(&tokens.refresh)
    .bind(tokens.expires_at)
    .bind(user_id)
    .execute(db)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------- repos

/// Shown when Memo has no usable GitHub token for the user.
const REAUTH: &str = "Memo can't reach your GitHub repos any more: sign in with GitHub again";

/// The user's GitHub token, refreshed first if it expires within 5 minutes.
pub async fn user_token(state: &AppState, user_id: i64) -> Result<String, AppError> {
    let gh = state
        .github
        .as_ref()
        .ok_or_else(|| AppError::BadRequest("GitHub is not set up on this server".into()))?;
    let _guard = gh.refresh_lock.lock().await;
    let row: Option<(Option<String>, Option<String>, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT github_token, github_refresh_token, github_token_expires_at FROM users WHERE id = ?",
    )
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((Some(access), refresh, expires_at)) = row else {
        return Err(AppError::GitHubAuth(REAUTH.into()));
    };
    if expires_at.is_none_or(|t| t > Utc::now() + Duration::minutes(5)) {
        return Ok(access);
    }
    let Some(refresh) = refresh else {
        return Err(AppError::GitHubAuth(REAUTH.into()));
    };
    let tokens = token_request(
        gh,
        serde_json::json!({
            "client_id": gh.client_id,
            "client_secret": gh.client_secret,
            "grant_type": "refresh_token",
            "refresh_token": refresh,
        }),
    )
    .await
    .map_err(|e| {
        tracing::warn!(user_id, "refreshing GitHub token: {e:#}");
        if e.is::<TokenRefused>() {
            // Revoked, or unused for 6 months: only a new sign-in helps.
            AppError::GitHubAuth(REAUTH.into())
        } else {
            // GitHub unreachable or failing: try again later.
            AppError::Internal(e.context("refreshing the GitHub token"))
        }
    })?;
    save_tokens(&state.db, user_id, &tokens).await?;
    Ok(tokens.access)
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GitHubRepo {
    pub full_name: String,
    pub private: bool,
    pub default_branch: String,
    pub description: Option<String>,
    pub pushed_at: Option<DateTime<Utc>>,
}

/// Every repo the user can read (and, for a GitHub App, that it was given),
/// most recently pushed first.
pub async fn list_repos(state: &AppState, user_id: i64) -> Result<Vec<GitHubRepo>, AppError> {
    let gh = state.github.as_ref().expect("user_token checked");
    let token = user_token(state, user_id).await?;
    let mut repos: Vec<GitHubRepo> = Vec::new();
    // 1000 repos is plenty for a picker.
    for page in 1..=10 {
        let batch: Vec<GitHubRepo> = gh
            .get(
                &token,
                &format!("/user/repos?per_page=100&page={page}&sort=pushed"),
            )
            .await
            .map_err(github_error)?;
        let done = batch.len() < 100;
        repos.extend(batch);
        if done {
            break;
        }
    }
    Ok(repos)
}

/// The repo, if the user can read it.
pub async fn find_repo(
    state: &AppState,
    user_id: i64,
    full_name: &str,
) -> Result<Option<GitHubRepo>, AppError> {
    let gh = state.github.as_ref().expect("user_token checked");
    let token = user_token(state, user_id).await?;
    let response = gh
        .get_response(&token, &format!("/repos/{full_name}"))
        .await
        .map_err(|e| github_error(e.into()))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let repo = response
        .error_for_status()
        .map_err(|e| github_error(e.into()))?
        .json()
        .await
        .map_err(|e| github_error(e.into()))?;
    Ok(Some(repo))
}

/// Where a GitHub App's user chooses which repos it can read.
pub fn install_url(state: &AppState) -> Option<String> {
    let slug = state.github.as_ref()?.app_slug.as_deref()?;
    Some(format!("https://github.com/apps/{slug}/installations/new"))
}

fn github_error(e: anyhow::Error) -> AppError {
    let status = e
        .downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status);
    match status {
        Some(reqwest::StatusCode::UNAUTHORIZED) => AppError::GitHubAuth(REAUTH.into()),
        // Rate limits, SSO enforcement on an organization, ...
        Some(status) => {
            tracing::warn!("GitHub API: {e:#}");
            AppError::BadRequest(format!("GitHub refused the request ({status})"))
        }
        None => AppError::Internal(e.context("GitHub API")),
    }
}

/// `owner/name`, as GitHub allows them.
pub fn valid_full_name(full_name: &str) -> bool {
    let ok = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    matches!(full_name.split_once('/'), Some((owner, name)) if ok(owner) && ok(name))
}

/// The Memo user this GitHub account signs in as, with its id and current
/// login recorded.
async fn find_user(db: &SqlitePool, account: &GitHubUser) -> anyhow::Result<Option<i64>> {
    // Known by id; otherwise allowed by login and not yet tied to an id.
    let id: Option<i64> = sqlx::query_scalar(
        r#"SELECT id FROM users
           WHERE github_id = ?1
              OR (github_id IS NULL AND github_login = ?2 COLLATE NOCASE)
           ORDER BY github_id IS NULL
           LIMIT 1"#,
    )
    .bind(account.id)
    .bind(&account.login)
    .fetch_optional(db)
    .await?;
    let Some(id) = id else { return Ok(None) };

    let mut tx = db.begin().await?;
    // A login belongs to one GitHub account at a time. If this account was
    // renamed to a login that was added for a user who never signed in, that
    // entry meant this account: drop it rather than fail on the unique index.
    sqlx::query(
        "UPDATE users SET github_login = NULL WHERE id != ? AND github_id IS NULL AND github_login = ? COLLATE NOCASE",
    )
    .bind(id)
    .bind(&account.login)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE users SET github_id = ?, github_login = ? WHERE id = ?")
        .bind(account.id)
        .bind(&account.login)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_state_cookie() {
        let mut headers = HeaderMap::new();
        headers.insert(COOKIE, "a=1; memo_oauth_state=abc; b=2".parse().unwrap());
        assert_eq!(cookie(&headers, STATE_COOKIE), Some("abc"));
        assert_eq!(cookie(&headers, "missing"), None);
    }

    async fn db() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        for (name, login) in [("simon", Some("slietar")), ("old", None)] {
            sqlx::query("INSERT INTO users (username, github_login) VALUES (?, ?)")
                .bind(name)
                .bind(login)
                .execute(&pool)
                .await
                .unwrap();
        }
        pool
    }

    fn account(id: i64, login: &str) -> GitHubUser {
        GitHubUser {
            id,
            login: login.into(),
        }
    }

    #[tokio::test]
    async fn matches_by_login_then_by_id() {
        let db = db().await;
        // First sign-in: by login, any case. Records the id.
        assert_eq!(
            find_user(&db, &account(42, "SLietar")).await.unwrap(),
            Some(1)
        );
        // Renamed on GitHub: still the same user, new login recorded.
        assert_eq!(
            find_user(&db, &account(42, "simon-l")).await.unwrap(),
            Some(1)
        );
        let login: String = sqlx::query_scalar("SELECT github_login FROM users WHERE id = 1")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(login, "simon-l");
        // Someone else who took the old login doesn't get in.
        assert_eq!(find_user(&db, &account(7, "slietar")).await.unwrap(), None);
        // Nor does an account nobody added.
        assert_eq!(find_user(&db, &account(8, "old")).await.unwrap(), None);

        // Renamed to a login that was added for a user who never signed in:
        // still the same user, and that unused entry is dropped.
        sqlx::query("INSERT INTO users (username, github_login) VALUES ('new', 'taken')")
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(
            find_user(&db, &account(42, "Taken")).await.unwrap(),
            Some(1)
        );
        assert_eq!(find_user(&db, &account(9, "taken")).await.unwrap(), None);
    }

    #[test]
    fn checks_full_names() {
        assert!(valid_full_name("slietar/memo-data"));
        assert!(valid_full_name("a.b/c_d"));
        assert!(!valid_full_name("slietar"));
        assert!(!valid_full_name("a/b/c"));
        assert!(!valid_full_name("../x"));
        assert!(!valid_full_name("a/b?x=1"));
    }

    #[test]
    fn authorize_url_has_client_and_state() {
        let url = authorize_url("cid", "s1");
        assert!(url.starts_with("https://github.com/login/oauth/authorize?"));
        assert!(url.contains("client_id=cid"));
        assert!(url.contains("state=s1"));
    }
}
