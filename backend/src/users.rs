//! Who can sign in, from the configuration: `[users.<username>] github =
//! "<login>"`. Applied at every start, so the configuration is the whole
//! list.
//!
//! - A listed user who doesn't exist yet is created.
//! - A user whose GitHub login changed is tied to the new one at its next
//!   sign-in, and signed out.
//! - A user who is no longer listed is signed out and can't sign in again;
//!   background syncs and notifications stop. Their data is kept, so
//!   listing them again brings everything back.
//!
//! Renaming a GitHub account needs the new login here too: until then, the
//! account can't sign in.

use std::collections::{BTreeMap, HashSet};

use serde::Deserialize;
use sqlx::SqlitePool;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserConfig {
    /// GitHub login this user signs in with.
    pub github: String,
}

pub type Users = BTreeMap<String, UserConfig>;

/// `MEMO_USERS`: comma-separated `username=github-login`, or just
/// `github-login` for a user named after it.
pub fn parse_list(list: &str) -> anyhow::Result<Users> {
    let mut users = Users::new();
    for entry in list.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let (username, login) = entry.split_once('=').unwrap_or((entry, entry));
        let (username, login) = (username.trim(), login.trim());
        anyhow::ensure!(
            users
                .insert(
                    username.to_owned(),
                    UserConfig {
                        github: login.to_owned()
                    }
                )
                .is_none(),
            "user `{username}` is listed twice"
        );
    }
    Ok(users)
}

/// GitHub logins: alphanumerics and single hyphens, at most 39 characters.
fn check_github_login(login: &str) -> anyhow::Result<()> {
    let valid = !login.is_empty()
        && login.len() <= 39
        && login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !login.starts_with('-');
    anyhow::ensure!(valid, "`{login}` is not a GitHub login");
    Ok(())
}

fn check(users: &Users) -> anyhow::Result<()> {
    let mut logins = HashSet::new();
    for (username, user) in users {
        anyhow::ensure!(!username.trim().is_empty(), "a user has an empty name");
        check_github_login(&user.github)?;
        anyhow::ensure!(
            logins.insert(user.github.to_ascii_lowercase()),
            "GitHub login `{}` is given to two users",
            user.github
        );
    }
    Ok(())
}

pub async fn apply(db: &SqlitePool, users: &Users) -> anyhow::Result<()> {
    check(users)?;
    if users.is_empty() {
        tracing::warn!("no users are configured: nobody can sign in");
    }

    let mut tx = db.begin().await?;
    let existing: Vec<(i64, String, Option<String>)> =
        sqlx::query_as("SELECT id, username, github_login FROM users")
            .fetch_all(&mut *tx)
            .await?;

    // Unlink first, so that a login can move from one user to another
    // without tripping the unique index.
    for (id, username, login) in &existing {
        let wanted = users.get(username).map(|u| &u.github);
        let same = match (login, wanted) {
            (Some(login), Some(wanted)) => login.eq_ignore_ascii_case(wanted),
            _ => false,
        };
        if same {
            continue;
        }
        let signed_out = sqlx::query("DELETE FROM sessions WHERE user_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        sqlx::query("UPDATE users SET github_login = NULL, github_id = NULL WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if wanted.is_none() && (login.is_some() || signed_out > 0) {
            tracing::info!("{username} is no longer configured: signed out, data kept");
        }
    }

    for (username, user) in users {
        let linked = existing.iter().any(|(_, name, login)| {
            name == username
                && login
                    .as_ref()
                    .is_some_and(|l| l.eq_ignore_ascii_case(&user.github))
        });
        if linked {
            continue;
        }
        let exists = existing.iter().any(|(_, name, _)| name == username);
        if exists {
            sqlx::query("UPDATE users SET github_login = ? WHERE username = ?")
                .bind(&user.github)
                .bind(username)
                .execute(&mut *tx)
                .await?;
            tracing::info!("{username} now signs in as GitHub user {}", user.github);
        } else {
            sqlx::query("INSERT INTO users (username, github_login) VALUES (?, ?)")
                .bind(username)
                .bind(&user.github)
                .execute(&mut *tx)
                .await?;
            tracing::info!(
                "created {username}, who signs in as GitHub user {}",
                user.github
            );
        }
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn db() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        pool
    }

    fn users(list: &str) -> Users {
        parse_list(list).unwrap()
    }

    async fn rows(db: &SqlitePool) -> Vec<(String, Option<String>, Option<i64>)> {
        sqlx::query_as("SELECT username, github_login, github_id FROM users ORDER BY username")
            .fetch_all(db)
            .await
            .unwrap()
    }

    async fn sessions(db: &SqlitePool, username: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM sessions s JOIN users u ON u.id = s.user_id WHERE u.username = ?",
        )
        .bind(username)
        .fetch_one(db)
        .await
        .unwrap()
    }

    async fn sign_in(db: &SqlitePool, username: &str, github_id: i64) {
        let id: i64 =
            sqlx::query_scalar("UPDATE users SET github_id = ? WHERE username = ? RETURNING id")
                .bind(github_id)
                .bind(username)
                .fetch_one(db)
                .await
                .unwrap();
        sqlx::query("INSERT INTO sessions (token_hash, user_id, created_at, expires_at) VALUES (?, ?, '', '')")
            .bind(format!("{username}-{github_id}"))
            .bind(id)
            .execute(db)
            .await
            .unwrap();
    }

    #[test]
    fn parses_the_env_list() {
        let parsed = users(" simon=slietar, alice ,");
        assert_eq!(parsed["simon"].github, "slietar");
        assert_eq!(parsed["alice"].github, "alice");
        assert!(parse_list("a,a=b").is_err());
        assert!(parse_list("").unwrap().is_empty());
    }

    #[test]
    fn rejects_bad_and_shared_logins() {
        assert!(check(&users("a=not a login")).is_err());
        assert!(check(&users("a=Same,b=same")).is_err());
        assert!(check(&users("a=-a")).is_err());
    }

    #[tokio::test]
    async fn creates_links_and_keeps_signed_in_users() {
        let db = db().await;
        // A user from before GitHub sign-in.
        sqlx::query("INSERT INTO users (username) VALUES ('simon')")
            .execute(&db)
            .await
            .unwrap();

        apply(&db, &users("simon=slietar,alice")).await.unwrap();
        assert_eq!(
            rows(&db).await,
            vec![
                ("alice".into(), Some("alice".into()), None),
                ("simon".into(), Some("slietar".into()), None),
            ]
        );

        // Same config again: nobody is signed out, ids stay.
        sign_in(&db, "simon", 42).await;
        apply(&db, &users("simon=SLietar,alice")).await.unwrap();
        assert_eq!(
            rows(&db).await[1],
            ("simon".into(), Some("slietar".into()), Some(42))
        );
        assert_eq!(sessions(&db, "simon").await, 1);
    }

    #[tokio::test]
    async fn changed_login_signs_out_and_unlinks() {
        let db = db().await;
        apply(&db, &users("simon=slietar")).await.unwrap();
        sign_in(&db, "simon", 42).await;

        apply(&db, &users("simon=other")).await.unwrap();
        assert_eq!(
            rows(&db).await,
            vec![("simon".into(), Some("other".into()), None)]
        );
        assert_eq!(sessions(&db, "simon").await, 0);
    }

    #[tokio::test]
    async fn removed_user_is_signed_out_and_kept() {
        let db = db().await;
        apply(&db, &users("simon=slietar,alice")).await.unwrap();
        sign_in(&db, "alice", 7).await;

        apply(&db, &users("simon=slietar")).await.unwrap();
        assert_eq!(rows(&db).await[0], ("alice".into(), None, None));
        assert_eq!(sessions(&db, "alice").await, 0);

        // Listed again: the same user (and its data) comes back.
        apply(&db, &users("simon=slietar,alice")).await.unwrap();
        assert_eq!(
            rows(&db).await[0],
            ("alice".into(), Some("alice".into()), None)
        );
    }

    #[tokio::test]
    async fn login_moves_between_users() {
        let db = db().await;
        apply(&db, &users("old=slietar")).await.unwrap();
        apply(&db, &users("new=slietar")).await.unwrap();
        assert_eq!(
            rows(&db).await,
            vec![
                ("new".into(), Some("slietar".into()), None),
                ("old".into(), None, None)
            ]
        );
    }
}
