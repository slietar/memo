//! Sign in with GitHub (OAuth web application flow).
//!
//! 1. `GET /api/auth/github` sets a short-lived `state` cookie and redirects
//!    to GitHub's authorize page.
//! 2. GitHub redirects back to `GET /api/auth/github/callback?code&state`.
//!    We check `state` against the cookie, trade the code for a GitHub token,
//!    read the account with it, and throw the GitHub token away: Memo never
//!    calls GitHub on the user's behalf.
//! 3. If the account belongs to a Memo user, we create a Memo session and
//!    redirect to `/#token=...`, which the PWA stores like it used to store
//!    the token from the password login. Otherwise `/#auth_error=...`.

use axum::Router;
use axum::extract::{Query, State};
use axum::http::header::{COOKIE, LOCATION, SET_COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::Deserialize;
use sqlx::SqlitePool;

use crate::auth;
use crate::state::AppState;

const STATE_COOKIE: &str = "memo_oauth_state";
const COOKIE_PATH: &str = "/api/auth/github";
const STATE_MAX_AGE_SECS: u32 = 600;

/// OAuth app credentials, from <https://github.com/settings/developers>.
#[derive(Clone)]
pub struct GitHubOAuth {
    pub client_id: String,
    pub client_secret: String,
    http: reqwest::Client,
}

impl GitHubOAuth {
    pub fn new(client_id: String, client_secret: String) -> anyhow::Result<Self> {
        Ok(Self {
            client_id,
            client_secret,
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
    // No scope: the public profile, which is all we read, needs none. The
    // redirect URI is left out so GitHub uses the app's registered callback.
    let mut url = reqwest::Url::parse("https://github.com/login/oauth/authorize").unwrap();
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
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
    error: Option<String>,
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

    let account = match fetch_account(gh, &code).await {
        Ok(account) => account,
        Err(e) => {
            tracing::warn!("GitHub sign-in failed: {e:#}");
            return error("github_failed", secure);
        }
    };

    match sign_in(&state, &account).await {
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

async fn fetch_account(gh: &GitHubOAuth, code: &str) -> anyhow::Result<GitHubUser> {
    let token: TokenResponse = gh
        .http
        .post("https://github.com/login/oauth/access_token")
        .header("Accept", "application/json")
        .json(&serde_json::json!({
            "client_id": gh.client_id,
            "client_secret": gh.client_secret,
            "code": code,
        }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let access_token = token.access_token.ok_or_else(|| {
        anyhow::anyhow!(
            "no access token: {}",
            token.error.as_deref().unwrap_or("unknown error")
        )
    })?;
    Ok(gh
        .http
        .get("https://api.github.com/user")
        .header("Accept", "application/vnd.github+json")
        .bearer_auth(access_token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}

/// The Memo user for this GitHub account, if any, and a new session for it.
async fn sign_in(state: &AppState, account: &GitHubUser) -> anyhow::Result<Option<String>> {
    match find_user(&state.db, account).await? {
        Some(id) => Ok(Some(auth::create_session(&state.db, id).await?)),
        None => Ok(None),
    }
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
    fn authorize_url_has_client_and_state() {
        let url = authorize_url("cid", "s1");
        assert!(url.starts_with("https://github.com/login/oauth/authorize?"));
        assert!(url.contains("client_id=cid"));
        assert!(url.contains("state=s1"));
    }
}
