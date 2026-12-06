use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::request::Parts;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::auth::{self, AuthUser};
use crate::collections::{self, enabled_sql, within_sql};
use crate::error::{AppError, AppResult};
use crate::scheduler::{CardState, Previews, Rating};
use crate::sshkey;
use crate::state::AppState;
use crate::sync::{self, SyncReport};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/me", get(me).patch(update_me))
        .route("/repo", get(get_repo).put(put_repo))
        .route("/repo/sync", post(sync_repo))
        .route("/repo/ssh-key", post(generate_ssh_key))
        .route("/collections", get(list_collections))
        .route("/collections/{name}", axum::routing::put(set_collection))
        .route("/entries", get(list_entries))
        .route("/entries/{id}", get(get_entry))
        .route("/review/queue", get(review_queue))
        .route("/review/sync", post(review_sync))
        .route("/stats", get(stats))
        .merge(crate::push::router())
}

// ---------------------------------------------------------------- auth

#[derive(Deserialize)]
struct LoginBody {
    username: String,
    password: String,
}

async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginBody>,
) -> AppResult<Json<Value>> {
    let row: Option<(i64, String)> =
        sqlx::query_as("SELECT id, password_hash FROM users WHERE username = ?")
            .bind(body.username.trim())
            .fetch_optional(&state.db)
            .await?;
    match row {
        Some((id, hash)) if auth::verify_password(&body.password, &hash) => {
            let token = auth::create_session(&state.db, id).await?;
            Ok(Json(json!({ "token": token })))
        }
        _ => Err(AppError::Unauthorized),
    }
}

async fn logout(State(state): State<AppState>, parts: Parts) -> AppResult<Json<Value>> {
    if let Some(token) = auth::bearer(&parts) {
        auth::delete_session(&state.db, token).await?;
    }
    Ok(Json(json!({ "ok": true })))
}

async fn me(user: AuthUser) -> Json<Value> {
    Json(json!({
        "id": user.id,
        "username": user.username,
        "desired_retention": user.desired_retention,
        "notify_enabled": user.notify_enabled,
        "notify_threshold": user.notify_threshold,
        "quiet_start": user.quiet_start,
        "quiet_end": user.quiet_end,
        "timezone": user.timezone,
    }))
}

#[derive(Deserialize)]
struct UpdateMe {
    desired_retention: Option<f64>,
    notify_enabled: Option<bool>,
    notify_threshold: Option<i64>,
    /// Minutes after local midnight; equal start and end turn quiet hours off.
    quiet_start: Option<i64>,
    quiet_end: Option<i64>,
    /// IANA time zone, e.g. "Europe/Paris".
    timezone: Option<String>,
}

async fn update_me(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<UpdateMe>,
) -> AppResult<Json<Value>> {
    if body
        .desired_retention
        .is_some_and(|r| !(0.7..=0.99).contains(&r))
    {
        return Err(AppError::BadRequest(
            "desired_retention must be between 0.7 and 0.99".into(),
        ));
    }
    if body
        .notify_threshold
        .is_some_and(|n| !(1..=10_000).contains(&n))
    {
        return Err(AppError::BadRequest(
            "notify_threshold must be between 1 and 10000".into(),
        ));
    }
    if [body.quiet_start, body.quiet_end]
        .iter()
        .flatten()
        .any(|m| !(0..1440).contains(m))
    {
        return Err(AppError::BadRequest(
            "quiet hours are minutes after midnight (0-1439)".into(),
        ));
    }
    if let Some(tz) = &body.timezone
        && tz.parse::<chrono_tz::Tz>().is_err()
    {
        return Err(AppError::BadRequest(format!("unknown time zone `{tz}`")));
    }
    sqlx::query(
        r#"UPDATE users SET
             desired_retention = COALESCE(?, desired_retention),
             notify_enabled = COALESCE(?, notify_enabled),
             notify_threshold = COALESCE(?, notify_threshold),
             quiet_start = COALESCE(?, quiet_start),
             quiet_end = COALESCE(?, quiet_end),
             timezone = COALESCE(?, timezone)
           WHERE id = ?"#,
    )
    .bind(body.desired_retention)
    .bind(body.notify_enabled)
    .bind(body.notify_threshold)
    .bind(body.quiet_start)
    .bind(body.quiet_end)
    .bind(&body.timezone)
    .bind(user.id)
    .execute(&state.db)
    .await?;
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------- repo

#[derive(sqlx::FromRow)]
struct RepoRow {
    url: String,
    branch: Option<String>,
    access_token: Option<String>,
    ssh_public_key: Option<String>,
    last_commit: Option<String>,
    last_synced_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
    last_warnings: String,
}

async fn get_repo(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    let row: Option<RepoRow> = sqlx::query_as("SELECT * FROM repos WHERE user_id = ?")
        .bind(user.id)
        .fetch_optional(&state.db)
        .await?;
    Ok(Json(match row {
        None => Value::Null,
        Some(r) => json!({
            "url": r.url,
            "branch": r.branch,
            "has_token": r.access_token.is_some(),
            "ssh_public_key": r.ssh_public_key,
            "last_commit": r.last_commit,
            "last_synced_at": r.last_synced_at,
            "last_error": r.last_error,
            "warnings": serde_json::from_str::<Value>(&r.last_warnings)?,
        }),
    }))
}

#[derive(Deserialize)]
struct PutRepo {
    url: String,
    branch: Option<String>,
    /// Omit to keep the current token, `null` to remove it.
    #[serde(default, deserialize_with = "double_option")]
    access_token: Option<Option<String>>,
    /// Unencrypted OpenSSH private key for SSH URLs. Omit to keep the
    /// current key, `null` to remove it.
    #[serde(default, deserialize_with = "double_option")]
    ssh_private_key: Option<Option<String>>,
}

fn double_option<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

async fn put_repo(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<PutRepo>,
) -> AppResult<Json<Value>> {
    let url = body.url.trim();
    if url.is_empty() {
        return Err(AppError::BadRequest("url is required".into()));
    }
    if url.contains('@') && url.starts_with("http") {
        return Err(AppError::BadRequest(
            "put the token in access_token, not in the URL".into(),
        ));
    }
    let branch = body
        .branch
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty());
    let token_given = body.access_token.is_some();
    let token = body
        .access_token
        .flatten()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());

    let key_given = body.ssh_private_key.is_some();
    let key = match body
        .ssh_private_key
        .flatten()
        .filter(|k| !k.trim().is_empty())
    {
        Some(pasted) => Some(sshkey::parse(&pasted).map_err(AppError::BadRequest)?),
        None => None,
    };

    sqlx::query(
        r#"INSERT INTO repos (user_id, url, branch, access_token, ssh_private_key, ssh_public_key)
           VALUES (?, ?, ?, ?, ?, ?)
           ON CONFLICT (user_id) DO UPDATE SET
             url = excluded.url, branch = excluded.branch,
             access_token = CASE WHEN ? THEN excluded.access_token ELSE repos.access_token END,
             ssh_private_key = CASE WHEN ? THEN excluded.ssh_private_key ELSE repos.ssh_private_key END,
             ssh_public_key = CASE WHEN ? THEN excluded.ssh_public_key ELSE repos.ssh_public_key END"#,
    )
    .bind(user.id)
    .bind(url)
    .bind(branch)
    .bind(token)
    .bind(key.as_ref().map(|k| &k.private))
    .bind(key.as_ref().map(|k| &k.public))
    .bind(token_given)
    .bind(key_given)
    .bind(key_given)
    .execute(&state.db)
    .await?;
    get_repo(State(state), user).await
}

/// Generate a new deploy key for the user's repo and return the public half
/// to add on GitHub (Settings → Deploy keys, read-only).
async fn generate_ssh_key(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    let pair = sshkey::generate(&format!("memo-{}", user.username))?;
    let updated =
        sqlx::query("UPDATE repos SET ssh_private_key = ?, ssh_public_key = ? WHERE user_id = ?")
            .bind(&pair.private)
            .bind(&pair.public)
            .bind(user.id)
            .execute(&state.db)
            .await?;
    if updated.rows_affected() == 0 {
        return Err(AppError::BadRequest("save a repository URL first".into()));
    }
    get_repo(State(state), user).await
}

async fn sync_repo(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<SyncReport>> {
    sync::sync_user(&state, user.id)
        .await
        .map(Json)
        .map_err(|e| AppError::BadRequest(format!("sync failed: {e:#}")))
}

// ---------------------------------------------------------------- entries

#[derive(sqlx::FromRow)]
struct EntryRow {
    id: String,
    path: String,
    kind: String,
    title: String,
    tags: String,
    front_matter: String,
    body: String,
    prompt: Option<String>,
    response: Option<String>,
    updated_at: DateTime<Utc>,
    collection: Option<String>,
}

#[derive(Serialize)]
struct EntryDto {
    id: String,
    path: String,
    kind: String,
    title: String,
    tags: Vec<String>,
    front_matter: Value,
    body: String,
    prompt: Option<String>,
    response: Option<String>,
    updated_at: DateTime<Utc>,
    collection: Option<String>,
}

impl TryFrom<EntryRow> for EntryDto {
    type Error = AppError;
    fn try_from(r: EntryRow) -> AppResult<Self> {
        Ok(EntryDto {
            id: r.id,
            path: r.path,
            kind: r.kind,
            title: r.title,
            tags: serde_json::from_str(&r.tags)?,
            front_matter: serde_json::from_str(&r.front_matter)?,
            body: r.body,
            prompt: r.prompt,
            response: r.response,
            updated_at: r.updated_at,
            collection: r.collection,
        })
    }
}

#[derive(sqlx::FromRow)]
struct StateRow {
    stability: f64,
    difficulty: f64,
    stability_fast: f64,
    due: DateTime<Utc>,
    last_review: DateTime<Utc>,
    first_review: DateTime<Utc>,
    reps: i64,
    lapses: i64,
}

impl From<StateRow> for CardState {
    fn from(r: StateRow) -> Self {
        CardState {
            stability: r.stability as f32,
            difficulty: r.difficulty as f32,
            stability_fast: r.stability_fast as f32,
            due: r.due,
            last_review: r.last_review,
            first_review: r.first_review,
            reps: r.reps,
            lapses: r.lapses,
        }
    }
}

#[derive(Serialize)]
struct StateDto {
    due: DateTime<Utc>,
    last_review: DateTime<Utc>,
    stability: f32,
    difficulty: f32,
    reps: i64,
    lapses: i64,
}

impl From<&CardState> for StateDto {
    fn from(s: &CardState) -> Self {
        StateDto {
            due: s.due,
            last_review: s.last_review,
            stability: s.stability,
            difficulty: s.difficulty,
            reps: s.reps,
            lapses: s.lapses,
        }
    }
}

macro_rules! select_entry {
    ($where:literal) => {
        concat!(
            "SELECT e.id, e.path, e.kind, e.title, e.tags, e.front_matter, e.body, e.prompt, e.response, e.updated_at, e.collection ",
            "FROM entries e WHERE ",
            $where
        )
    };
}

async fn load_state(
    state: &AppState,
    user_id: i64,
    entry_id: &str,
) -> AppResult<Option<CardState>> {
    let row: Option<StateRow> =
        sqlx::query_as("SELECT * FROM review_state WHERE user_id = ? AND entry_id = ?")
            .bind(user_id)
            .bind(entry_id)
            .fetch_optional(&state.db)
            .await?;
    Ok(row.map(Into::into))
}

#[derive(Deserialize)]
struct ListQuery {
    tag: Option<String>,
    collection: Option<String>,
    q: Option<String>,
}

async fn list_entries(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<ListQuery>,
) -> AppResult<Json<Value>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: String,
        path: String,
        kind: String,
        title: String,
        tags: String,
        collection: Option<String>,
        enabled: bool,
        due: Option<DateTime<Utc>>,
    }
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT e.id, e.path, e.kind, e.title, e.tags, e.collection, r.due, ",
        enabled_sql!(),
        r#" AS enabled
               FROM entries e
               LEFT JOIN review_state r ON r.user_id = e.user_id AND r.entry_id = e.id
               WHERE e.user_id = ? AND e.deleted_at IS NULL AND "#,
        within_sql!(),
        r#" AND (? IS NULL OR EXISTS (SELECT 1 FROM json_each(e.tags) WHERE value = ?))
               AND (? IS NULL OR e.title LIKE '%' || ? || '%' OR e.body LIKE '%' || ? || '%')
               ORDER BY e.path"#
    ))
    .bind(user.id)
    .bind(&query.collection)
    .bind(&query.collection)
    .bind(&query.collection)
    .bind(&query.collection)
    .bind(&query.tag)
    .bind(&query.tag)
    .bind(&query.q)
    .bind(&query.q)
    .bind(&query.q)
    .fetch_all(&state.db)
    .await?;

    let items = rows
        .into_iter()
        .map(|r| {
            Ok(json!({
                "id": r.id, "path": r.path, "kind": r.kind, "title": r.title,
                "tags": serde_json::from_str::<Value>(&r.tags)?, "due": r.due,
                "collection": r.collection, "enabled": r.enabled,
            }))
        })
        .collect::<AppResult<Vec<_>>>()?;
    Ok(Json(json!({ "entries": items })))
}

async fn get_entry(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    let row: EntryRow = sqlx::query_as(select_entry!(
        "e.user_id = ? AND e.id = ? AND e.deleted_at IS NULL"
    ))
    .bind(user.id)
    .bind(&id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("no entry `{id}`")))?;
    let card_state = load_state(&state, user.id, &id).await?;
    Ok(Json(json!({
        "entry": EntryDto::try_from(row)?,
        "state": card_state.as_ref().map(StateDto::from),
    })))
}

// ---------------------------------------------------------------- collections

#[derive(Serialize)]
struct CollectionDto {
    /// Folder path, e.g. `geography/capitals`.
    name: String,
    /// Whether entries directly in this folder are reviewed.
    enabled: bool,
    /// Entries in this folder and every folder below it.
    entries: i64,
    /// Never-reviewed entries, below here, in enabled folders only.
    unseen: i64,
    /// Due entries, below here, in enabled folders only.
    due_now: i64,
}

async fn load_collection_settings(
    db: impl sqlx::SqliteExecutor<'_>,
    user_id: i64,
) -> AppResult<HashMap<String, bool>> {
    let rows: Vec<(String, bool)> =
        sqlx::query_as("SELECT name, enabled FROM collection_settings WHERE user_id = ?")
            .bind(user_id)
            .fetch_all(db)
            .await?;
    Ok(rows.into_iter().collect())
}

/// Every folder that holds entries, and every folder above those, in tree
/// order.
async fn list_collections(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        name: String,
        entries: i64,
        unseen: i64,
        due_now: i64,
    }
    // Counts per folder, for the entries directly in it.
    let rows: Vec<Row> = sqlx::query_as(
        r#"SELECT e.collection AS name,
                  COUNT(*) AS entries,
                  COALESCE(SUM(r.entry_id IS NULL), 0) AS unseen,
                  COALESCE(SUM(r.due <= ?), 0) AS due_now
           FROM entries e
           LEFT JOIN review_state r ON r.user_id = e.user_id AND r.entry_id = e.id
           WHERE e.user_id = ? AND e.deleted_at IS NULL AND e.suspended = 0
             AND e.collection IS NOT NULL
           GROUP BY e.collection"#,
    )
    .bind(Utc::now())
    .bind(user.id)
    .fetch_all(&state.db)
    .await?;
    let settings = load_collection_settings(&state.db, user.id).await?;

    let mut by_name: HashMap<&str, CollectionDto> = HashMap::new();
    for row in &rows {
        let enabled = collections::is_enabled(&settings, &row.name);
        for name in collections::with_ancestors(&row.name) {
            let c = by_name.entry(name).or_insert_with(|| CollectionDto {
                name: name.to_owned(),
                enabled: collections::is_enabled(&settings, name),
                entries: 0,
                unseen: 0,
                due_now: 0,
            });
            c.entries += row.entries;
            if enabled {
                c.unseen += row.unseen;
                c.due_now += row.due_now;
            }
        }
    }
    let mut list: Vec<CollectionDto> = by_name.into_values().collect();
    list.sort_by(|a, b| collections::tree_order(&a.name, &b.name));
    Ok(Json(json!({ "collections": list })))
}

#[derive(Deserialize)]
struct SetCollection {
    enabled: bool,
}

/// Switch a folder on or off, with everything below it: settings made
/// further down are cleared, and can be made again afterwards.
async fn set_collection(
    State(state): State<AppState>,
    user: AuthUser,
    Path(name): Path<String>,
    Json(body): Json<SetCollection>,
) -> AppResult<Json<Value>> {
    let name = name.trim_matches('/').to_owned();
    if name.is_empty() {
        return Err(AppError::BadRequest("collection name is empty".into()));
    }
    let mut tx = state.db.begin().await?;
    sqlx::query(
        r#"DELETE FROM collection_settings
           WHERE user_id = ? AND (name = ? OR substr(name, 1, length(?) + 1) = ? || '/')"#,
    )
    .bind(user.id)
    .bind(&name)
    .bind(&name)
    .bind(&name)
    .execute(&mut *tx)
    .await?;
    // Only keep a setting that differs from what the folder inherits.
    let settings = load_collection_settings(&mut *tx, user.id).await?;
    if collections::inherited(&settings, &name) != body.enabled {
        sqlx::query("INSERT INTO collection_settings (user_id, name, enabled) VALUES (?, ?, ?)")
            .bind(user.id)
            .bind(&name)
            .bind(body.enabled)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Json(json!({ "name": name, "enabled": body.enabled })))
}

// ---------------------------------------------------------------- review

#[derive(Deserialize)]
struct QueueQuery {
    /// Also include cards that fall due within this many hours, so the
    /// client can keep reviewing offline. Default 24.
    horizon_hours: Option<i64>,
}

#[derive(Serialize)]
struct QueueItem {
    entry: EntryDto,
    state: Option<StateDto>,
    previews: Previews,
}

/// Cards under review that are due within the horizon, then every card not
/// seen yet. There is no daily quota: new cards are only learned when the
/// user opens the "New" tab, so the client gets all of them.
async fn review_queue(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<QueueQuery>,
) -> AppResult<Json<Value>> {
    let now = Utc::now();
    let horizon = now + Duration::hours(query.horizon_hours.unwrap_or(24).clamp(0, 24 * 14));
    let retention = user.desired_retention as f32;

    let due_rows: Vec<(String,)> = sqlx::query_as(concat!(
        r#"SELECT e.id FROM entries e
               JOIN review_state r ON r.user_id = e.user_id AND r.entry_id = e.id
               WHERE e.user_id = ? AND e.deleted_at IS NULL AND e.suspended = 0
                 AND r.due <= ? AND "#,
        enabled_sql!(),
        " ORDER BY r.due LIMIT 1000"
    ))
    .bind(user.id)
    .bind(horizon)
    .fetch_all(&state.db)
    .await?;

    let new_rows: Vec<(String,)> = sqlx::query_as(concat!(
        r#"SELECT e.id FROM entries e
               LEFT JOIN review_state r ON r.user_id = e.user_id AND r.entry_id = e.id
               WHERE e.user_id = ? AND e.deleted_at IS NULL AND e.suspended = 0
                 AND r.entry_id IS NULL AND "#,
        enabled_sql!(),
        " ORDER BY e.path"
    ))
    .bind(user.id)
    .fetch_all(&state.db)
    .await?;

    let mut items = Vec::new();
    for (id,) in due_rows.iter().chain(new_rows.iter()) {
        let row: EntryRow = sqlx::query_as(select_entry!("e.user_id = ? AND e.id = ?"))
            .bind(user.id)
            .bind(id)
            .fetch_one(&state.db)
            .await?;
        let card_state = load_state(&state, user.id, id).await?;
        let at = card_state.as_ref().map(|s| s.due.max(now)).unwrap_or(now);
        let previews = state
            .scheduler
            .previews(card_state.as_ref(), at, retention)?;
        items.push(QueueItem {
            entry: row.try_into()?,
            state: card_state.as_ref().map(StateDto::from),
            previews,
        });
    }

    Ok(Json(json!({
        "generated_at": now,
        "horizon": horizon,
        "items": items,
    })))
}

#[derive(Deserialize)]
struct ReviewIn {
    /// Client-generated UUID; replays are ignored.
    id: String,
    entry_id: String,
    rating: u8,
    reviewed_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct ReviewBatch {
    reviews: Vec<ReviewIn>,
}

async fn review_sync(
    State(state): State<AppState>,
    user: AuthUser,
    Json(mut batch): Json<ReviewBatch>,
) -> AppResult<Json<Value>> {
    let now = Utc::now();
    let retention = user.desired_retention as f32;
    batch.reviews.sort_by_key(|r| r.reviewed_at);

    let mut applied = Vec::new();
    let mut duplicates = Vec::new();
    let mut rejected = Vec::new();

    let mut tx = state.db.begin().await?;
    for r in batch.reviews {
        let Some(rating) = Rating::from_u8(r.rating) else {
            rejected.push(json!({ "id": r.id, "reason": "rating must be 1-4" }));
            continue;
        };
        if uuid::Uuid::parse_str(&r.id).is_err() {
            rejected.push(json!({ "id": r.id, "reason": "id must be a UUID" }));
            continue;
        }
        // Don't trust client clocks from the future.
        let reviewed_at = r.reviewed_at.min(now);

        let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM review_log WHERE id = ?")
            .bind(&r.id)
            .fetch_optional(&mut *tx)
            .await?;
        if exists.is_some() {
            duplicates.push(r.id);
            continue;
        }

        let prev: Option<CardState> = sqlx::query_as::<_, StateRow>(
            "SELECT * FROM review_state WHERE user_id = ? AND entry_id = ?",
        )
        .bind(user.id)
        .bind(&r.entry_id)
        .fetch_optional(&mut *tx)
        .await?
        .map(Into::into);

        // A review older than the latest one already applied (e.g. a second
        // device syncing late) is logged but does not rewind the schedule.
        let stale = prev.as_ref().is_some_and(|p| reviewed_at < p.last_review);
        let outcome = if stale {
            None
        } else {
            Some(
                state
                    .scheduler
                    .review(prev.as_ref(), rating, reviewed_at, retention)?,
            )
        };

        sqlx::query(
            r#"INSERT INTO review_log
               (id, user_id, entry_id, rating, reviewed_at, received_at, elapsed_days, scheduled_days, applied)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
        )
        .bind(&r.id)
        .bind(user.id)
        .bind(&r.entry_id)
        .bind(r.rating as i64)
        .bind(reviewed_at)
        .bind(now)
        .bind(outcome.as_ref().map(|o| o.elapsed_days))
        .bind(outcome.as_ref().map(|o| o.scheduled_days))
        .bind(outcome.is_some())
        .execute(&mut *tx)
        .await?;

        if let Some(o) = outcome {
            let s = &o.state;
            sqlx::query(
                r#"INSERT INTO review_state
                   (user_id, entry_id, stability, difficulty, stability_fast, due, last_review, first_review, reps, lapses)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT (user_id, entry_id) DO UPDATE SET
                     stability = excluded.stability, difficulty = excluded.difficulty,
                     stability_fast = excluded.stability_fast, due = excluded.due,
                     last_review = excluded.last_review, reps = excluded.reps, lapses = excluded.lapses"#,
            )
            .bind(user.id)
            .bind(&r.entry_id)
            .bind(s.stability as f64)
            .bind(s.difficulty as f64)
            .bind(s.stability_fast as f64)
            .bind(s.due)
            .bind(s.last_review)
            .bind(s.first_review)
            .bind(s.reps)
            .bind(s.lapses)
            .execute(&mut *tx)
            .await?;
            applied.push(json!({ "id": r.id, "entry_id": r.entry_id, "due": s.due }));
        } else {
            applied.push(json!({ "id": r.id, "entry_id": r.entry_id, "stale": true }));
        }
    }
    tx.commit().await?;

    Ok(Json(
        json!({ "applied": applied, "duplicates": duplicates, "rejected": rejected }),
    ))
}

async fn stats(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    let now = Utc::now();
    let (total, unseen, due_now): (i64, i64, i64) = sqlx::query_as(
        concat!(
            r#"SELECT COUNT(*),
                      COALESCE(SUM(r.entry_id IS NULL), 0),
                      COALESCE(SUM(r.due <= ?), 0)
               FROM entries e LEFT JOIN review_state r ON r.user_id = e.user_id AND r.entry_id = e.id
               WHERE e.user_id = ? AND e.deleted_at IS NULL AND e.suspended = 0 AND "#,
            enabled_sql!()
        ),
    )
    .bind(now)
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;
    let reviews_24h: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM review_log WHERE user_id = ? AND reviewed_at >= ?",
    )
    .bind(user.id)
    .bind(now - Duration::hours(24))
    .fetch_one(&state.db)
    .await?;
    Ok(Json(json!({
        "total": total, "unseen": unseen, "due_now": due_now, "reviews_24h": reviews_24h,
    })))
}
