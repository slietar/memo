//! Pull a user's repo and refresh their `entries` cache.

use std::collections::HashMap;

use chrono::Utc;
use serde::Serialize;
use sqlx::SqlitePool;

use crate::collections;
use crate::entry;
use crate::error::AppError;
use crate::git::{self, RemoteSpec};
use crate::github;
use crate::state::AppState;

#[derive(Debug, Clone, Serialize)]
pub struct Warning {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncReport {
    pub commit: String,
    pub imported: usize,
    pub removed: u64,
    pub warnings: Vec<Warning>,
}

#[derive(sqlx::FromRow)]
struct RepoRow {
    full_name: String,
    branch: Option<String>,
}

async fn record_error(state: &AppState, user_id: i64, msg: &str) -> anyhow::Result<()> {
    sqlx::query("UPDATE repos SET last_error = ?, last_synced_at = ? WHERE user_id = ?")
        .bind(msg)
        .bind(Utc::now())
        .bind(user_id)
        .execute(&state.db)
        .await?;
    Ok(())
}

pub async fn sync_user(state: &AppState, user_id: i64) -> anyhow::Result<SyncReport> {
    // One sync per user at a time.
    let lock = state.sync_lock(user_id).await;
    let _guard = lock.lock().await;

    let repo: RepoRow = sqlx::query_as("SELECT full_name, branch FROM repos WHERE user_id = ?")
        .bind(user_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| anyhow::anyhow!("no repository configured"))?;

    // Kept as an `AppError` inside the `anyhow::Error`, so the API can tell
    // the user to sign in again.
    let token = match github::user_token(state, user_id).await {
        Ok(t) => t,
        Err(e) => {
            record_error(state, user_id, &e.to_string()).await?;
            return Err(e.into());
        }
    };

    let repo_dir = state.data_dir.join("repos").join(format!("{user_id}.git"));
    let full_name = repo.full_name.clone();
    let url = format!("https://github.com/{}.git", repo.full_name);
    let fetched = tokio::task::spawn_blocking(move || {
        git::fetch_snapshot(
            &repo_dir,
            &RemoteSpec {
                url: &url,
                branch: repo.branch.as_deref(),
                token: Some(&token),
            },
        )
    })
    .await?;

    let snapshot = match fetched {
        Ok(s) => s,
        Err(e) => {
            // Git's own error doesn't say why it was refused: ask GitHub
            // whether the token still works and still reaches the repo.
            let err = match github::find_repo(state, user_id, &full_name).await {
                Err(e @ AppError::GitHubAuth(_)) => anyhow::Error::from(e),
                Ok(None) => anyhow::Error::from(AppError::BadRequest(format!(
                    "Memo can no longer read {full_name}: give it access on GitHub, or pick another repository"
                ))),
                _ => e,
            };
            record_error(state, user_id, &format!("{err:#}")).await?;
            return Err(err);
        }
    };

    let report = apply_snapshot(&state.db, user_id, snapshot).await?;
    tracing::info!(user_id, commit = %report.commit, imported = report.imported, warnings = report.warnings.len(), "synced");
    Ok(report)
}

async fn apply_snapshot(
    db: &SqlitePool,
    user_id: i64,
    snapshot: git::Snapshot,
) -> anyhow::Result<SyncReport> {
    let mut warnings: Vec<Warning> = snapshot
        .non_utf8
        .into_iter()
        .map(|path| Warning {
            path,
            reason: "not valid UTF-8".into(),
        })
        .collect();

    let mut parsed: HashMap<String, (String, entry::ParsedEntry)> = HashMap::new();
    for (path, text) in &snapshot.files {
        match entry::parse(path, text) {
            Ok(e) => {
                if let Some((first, _)) = parsed.get(&e.id) {
                    warnings.push(Warning {
                        path: path.clone(),
                        reason: format!("duplicate id `{}` (already used by {first})", e.id),
                    });
                } else {
                    parsed.insert(e.id.clone(), (path.clone(), e));
                }
            }
            // A plain README without front matter is normal; don't nag.
            Err(entry::ParseError::NoFrontMatter) if is_readme(path) => {}
            Err(err) => warnings.push(Warning {
                path: path.clone(),
                reason: err.to_string(),
            }),
        }
    }

    let now = Utc::now();
    let mut tx = db.begin().await?;

    // Mark everything deleted, then resurrect what is still present.
    let removed_before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM entries WHERE user_id = ? AND deleted_at IS NULL")
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await?;
    sqlx::query("UPDATE entries SET deleted_at = ? WHERE user_id = ? AND deleted_at IS NULL")
        .bind(now)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    let mut previously_live = 0i64;
    for (path, e) in parsed.values() {
        let was_live: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM entries WHERE user_id = ? AND id = ? AND deleted_at = ?",
        )
        .bind(user_id)
        .bind(&e.id)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;
        previously_live += was_live.unwrap_or(0);

        sqlx::query(
            r#"INSERT INTO entries
                (user_id, id, path, kind, title, tags, front_matter, body, prompt, response,
                 suspended, content_hash, updated_at, collection, deleted_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL)
               ON CONFLICT (user_id, id) DO UPDATE SET
                 path = excluded.path, kind = excluded.kind, title = excluded.title,
                 tags = excluded.tags, front_matter = excluded.front_matter,
                 body = excluded.body, prompt = excluded.prompt, response = excluded.response,
                 suspended = excluded.suspended, collection = excluded.collection,
                 deleted_at = NULL,
                 updated_at = CASE WHEN entries.content_hash = excluded.content_hash
                                   THEN entries.updated_at ELSE excluded.updated_at END,
                 content_hash = excluded.content_hash"#,
        )
        .bind(user_id)
        .bind(&e.id)
        .bind(path)
        .bind(e.kind.as_str())
        .bind(&e.title)
        .bind(serde_json::to_string(&e.tags)?)
        .bind(serde_json::to_string(&e.front_matter)?)
        .bind(&e.body)
        .bind(&e.prompt)
        .bind(&e.response)
        .bind(e.suspended)
        .bind(&e.content_hash)
        .bind(now)
        .bind(collections::of_path(path))
        .execute(&mut *tx)
        .await?;
    }

    warnings.sort_by(|a, b| a.path.cmp(&b.path));
    sqlx::query(
        "UPDATE repos SET last_commit = ?, last_synced_at = ?, last_error = NULL, last_warnings = ? WHERE user_id = ?",
    )
    .bind(&snapshot.commit)
    .bind(now)
    .bind(serde_json::to_string(&warnings)?)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(SyncReport {
        commit: snapshot.commit,
        imported: parsed.len(),
        removed: (removed_before - previously_live).max(0) as u64,
        warnings,
    })
}

fn is_readme(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|n| n.eq_ignore_ascii_case("readme.md"))
}

/// Re-sync every configured repo on an interval.
pub fn spawn_periodic(state: AppState, every: std::time::Duration) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(every);
        ticker.tick().await; // skip the immediate first tick
        loop {
            ticker.tick().await;
            let users: Vec<i64> = match sqlx::query_scalar(
                // Users who can still sign in.
                "SELECT r.user_id FROM repos r JOIN users u ON u.id = r.user_id WHERE u.github_login IS NOT NULL",
            )
                .fetch_all(&state.db)
                .await
            {
                Ok(u) => u,
                Err(e) => {
                    tracing::warn!("periodic sync: {e}");
                    continue;
                }
            };
            for user_id in users {
                if let Err(e) = sync_user(&state, user_id).await {
                    tracing::warn!(user_id, "periodic sync failed: {e:#}");
                }
            }
        }
    });
}
