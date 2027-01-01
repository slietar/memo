//! Web Push: the server's VAPID key, device subscriptions, and the backlog
//! reminder.
//!
//! The reminder fires once the number of due cards reaches the user's
//! threshold. It is edge-triggered: one ping when the count crosses the
//! threshold, then nothing until it drops below again (the user reviewed),
//! apart from a nudge every `REPEAT_AFTER` if the backlog is left alone.
//! Relearning cards ("Again", back in 10 minutes) count like any other due
//! card. New cards never count: they are only learned when the user chooses
//! to, from the "New" tab. No ping during quiet hours (one crossing during the night
//! is delivered when they end) or while the user is mid-session.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use web_push_native::jwt_simple::algorithms::{ECDSAP256PublicKeyLike as _, ES256KeyPair};
use web_push_native::{Auth, WebPushBuilder, p256};

use crate::auth::AuthUser;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// Reviewing this recently means a session is under way: hold the ping.
const IN_SESSION: Duration = Duration::minutes(15);
/// If the backlog stays above the threshold, remind again after this long.
const REPEAT_AFTER: Duration = Duration::hours(24);
/// How long a push service keeps trying to deliver a reminder to a device
/// that is off. Past this, the count it shows would be stale anyway.
const REMINDER_TTL: std::time::Duration = std::time::Duration::from_secs(4 * 3600);
/// How often the notifier wakes up.
const TICK: std::time::Duration = std::time::Duration::from_secs(60);

/// Hosts of the browsers' push services. Subscriptions are only accepted for
/// these, so the server can't be made to POST to arbitrary URLs.
const PUSH_HOST_SUFFIXES: &[&str] = &[
    "fcm.googleapis.com",        // Chrome, Edge on Android, Brave, ...
    "push.services.mozilla.com", // Firefox
    "push.apple.com",            // Safari, iOS home-screen apps
    "notify.windows.com",        // Edge on Windows
];

pub struct Push {
    key: ES256KeyPair,
    /// `sub` claim of the VAPID token: a `mailto:` or `https:` URL where the
    /// push service can reach the operator. Apple rejects placeholders such
    /// as `localhost`.
    subject: String,
    http: reqwest::Client,
}

impl Push {
    /// Loads the VAPID key from the DB, creating it on first start.
    pub async fn load(db: &SqlitePool, subject: String) -> anyhow::Result<Self> {
        let stored: Option<String> =
            sqlx::query_scalar("SELECT value FROM server_keys WHERE name = 'vapid'")
                .fetch_optional(db)
                .await?;
        let key = match stored {
            Some(b64) => ES256KeyPair::from_bytes(&B64.decode(b64)?)?,
            None => {
                let key = ES256KeyPair::generate();
                sqlx::query("INSERT INTO server_keys (name, value) VALUES ('vapid', ?)")
                    .bind(B64.encode(key.to_bytes()))
                    .execute(db)
                    .await?;
                tracing::info!("generated a new VAPID key");
                key
            }
        };
        Ok(Self {
            key,
            subject,
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()?,
        })
    }

    /// The `applicationServerKey` browsers need to subscribe: the uncompressed
    /// P-256 public key, base64url.
    pub fn public_key(&self) -> String {
        B64.encode(self.key.public_key().public_key().to_bytes_uncompressed())
    }

    async fn send_one(&self, sub: &Subscription, payload: &[u8]) -> Delivery {
        let request = match build_request(&self.key, &self.subject, sub, payload) {
            Ok(r) => r,
            Err(e) => return Delivery::Failed(format!("building request: {e:#}")),
        };
        let (parts, body) = request.into_parts();
        let mut req = self
            .http
            .post(parts.uri.to_string())
            .header("Urgency", "normal")
            .body(body);
        for (name, value) in &parts.headers {
            req = req.header(name.as_str(), value.as_bytes());
        }
        match req.send().await {
            Ok(res) if res.status().is_success() => Delivery::Sent,
            // The subscription expired or the user revoked permission.
            Ok(res) if matches!(res.status().as_u16(), 404 | 410) => Delivery::Gone,
            Ok(res) => {
                let status = res.status();
                let text = res.text().await.unwrap_or_default();
                Delivery::Failed(format!(
                    "{status}: {}",
                    text.chars().take(200).collect::<String>()
                ))
            }
            Err(e) => Delivery::Failed(e.to_string()),
        }
    }
}

fn build_request(
    key: &ES256KeyPair,
    subject: &str,
    sub: &Subscription,
    payload: &[u8],
) -> anyhow::Result<axum::http::Request<Vec<u8>>> {
    let public = p256::PublicKey::from_sec1_bytes(&B64.decode(sub.p256dh.trim_end_matches('='))?)?;
    let auth: [u8; 16] = B64
        .decode(sub.auth.trim_end_matches('='))?
        .try_into()
        .map_err(|_| anyhow::anyhow!("auth secret must be 16 bytes"))?;
    let builder = WebPushBuilder::new(sub.endpoint.parse()?, public, Auth::from(auth))
        .with_valid_duration(REMINDER_TTL)
        .with_vapid(key, subject);
    Ok(builder.build(payload)?)
}

enum Delivery {
    Sent,
    Gone,
    Failed(String),
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct Subscription {
    endpoint: String,
    p256dh: String,
    auth: String,
}

#[derive(Debug, Default, Serialize)]
pub struct SendReport {
    pub sent: usize,
    pub removed: usize,
    pub failed: Vec<String>,
}

/// What the service worker receives (see `frontend/public/push-sw.js`).
#[derive(Debug, Serialize)]
pub struct Notification {
    pub title: String,
    pub body: String,
    /// Page to open when the notification is tapped.
    pub url: String,
    /// Replaces an earlier notification with the same tag instead of
    /// stacking.
    pub tag: String,
}

/// Sends to every device of a user, dropping subscriptions that are gone.
pub async fn send_to_user(
    state: &AppState,
    user_id: i64,
    notification: &Notification,
) -> anyhow::Result<SendReport> {
    let subs: Vec<Subscription> =
        sqlx::query_as("SELECT endpoint, p256dh, auth FROM push_subscriptions WHERE user_id = ?")
            .bind(user_id)
            .fetch_all(&state.db)
            .await?;
    let payload = serde_json::to_vec(notification)?;
    let mut report = SendReport::default();
    for sub in subs {
        match state.push.send_one(&sub, &payload).await {
            Delivery::Sent => {
                report.sent += 1;
                sqlx::query(
                    "UPDATE push_subscriptions SET last_success_at = ?, last_error = NULL WHERE endpoint = ?",
                )
                .bind(Utc::now())
                .bind(&sub.endpoint)
                .execute(&state.db)
                .await?;
            }
            Delivery::Gone => {
                report.removed += 1;
                sqlx::query("DELETE FROM push_subscriptions WHERE endpoint = ?")
                    .bind(&sub.endpoint)
                    .execute(&state.db)
                    .await?;
            }
            Delivery::Failed(error) => {
                tracing::warn!(user_id, endpoint = %sub.endpoint, "push failed: {error}");
                sqlx::query("UPDATE push_subscriptions SET last_error = ? WHERE endpoint = ?")
                    .bind(&error)
                    .bind(&sub.endpoint)
                    .execute(&state.db)
                    .await?;
                report.failed.push(error);
            }
        }
    }
    Ok(report)
}

// ---------------------------------------------------------------- reminder

/// Reviews due now, with the same rules as the review queue (suspended,
/// deleted and disabled collections excluded).
pub async fn due_count(db: &SqlitePool, user_id: i64, now: DateTime<Utc>) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar(concat!(
        r#"SELECT COUNT(*)
               FROM entries e JOIN review_state r ON r.user_id = e.user_id AND r.entry_id = e.id
               WHERE e.user_id = ? AND e.deleted_at IS NULL AND e.suspended = 0 AND r.due <= ?
                 AND "#,
        crate::collections::enabled_sql!()
    ))
    .bind(user_id)
    .bind(now)
    .fetch_one(db)
    .await?)
}

/// Whether `now` falls in the quiet window [start, end), which may wrap past
/// midnight. Minutes after local midnight; start == end means never quiet.
fn is_quiet(now: DateTime<Utc>, tz: Tz, start: i64, end: i64) -> bool {
    use chrono::Timelike;
    let local = now.with_timezone(&tz);
    let m = i64::from(local.hour() * 60 + local.minute());
    if start == end {
        false
    } else if start < end {
        (start..end).contains(&m)
    } else {
        m >= start || m < end
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Nothing,
    /// The count is below the threshold: the next crossing may ping.
    Arm,
    Send,
}

struct Inputs {
    count: i64,
    threshold: i64,
    armed: bool,
    quiet: bool,
    last_notified: Option<DateTime<Utc>>,
    last_review: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
}

fn decide(i: &Inputs) -> Action {
    if i.count < i.threshold.max(1) {
        return if i.armed {
            Action::Nothing
        } else {
            Action::Arm
        };
    }
    if i.quiet || i.last_review.is_some_and(|r| i.now - r < IN_SESSION) {
        return Action::Nothing;
    }
    let stale = i.last_notified.is_none_or(|t| i.now - t >= REPEAT_AFTER);
    if i.armed || stale {
        Action::Send
    } else {
        Action::Nothing
    }
}

fn plural(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn reminder_text(due: i64) -> String {
    format!("{} to review.", plural(due, "card", "cards"))
}

#[derive(sqlx::FromRow)]
struct ReminderUser {
    id: i64,
    notify_threshold: i64,
    quiet_start: i64,
    quiet_end: i64,
    timezone: String,
    notify_armed: bool,
    last_notified_at: Option<DateTime<Utc>>,
}

async fn run_reminders(state: &AppState, now: DateTime<Utc>) -> anyhow::Result<()> {
    let users: Vec<ReminderUser> = sqlx::query_as(
        r#"SELECT id, notify_threshold, quiet_start, quiet_end,
                  timezone, notify_armed, last_notified_at
           FROM users
           WHERE notify_enabled = 1
             -- Users who can still sign in.
             AND github_login IS NOT NULL
             AND EXISTS (SELECT 1 FROM push_subscriptions p WHERE p.user_id = users.id)"#,
    )
    .fetch_all(&state.db)
    .await?;
    for user in users {
        if let Err(e) = remind(state, &user, now).await {
            tracing::warn!(user_id = user.id, "reminder: {e:#}");
        }
    }
    Ok(())
}

async fn remind(state: &AppState, user: &ReminderUser, now: DateTime<Utc>) -> anyhow::Result<()> {
    let tz: Tz = user.timezone.parse().unwrap_or(Tz::UTC);
    let due = due_count(&state.db, user.id, now).await?;
    let last_review: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT MAX(reviewed_at) FROM review_log WHERE user_id = ?")
            .bind(user.id)
            .fetch_one(&state.db)
            .await?;
    let action = decide(&Inputs {
        count: due,
        threshold: user.notify_threshold,
        armed: user.notify_armed,
        quiet: is_quiet(now, tz, user.quiet_start, user.quiet_end),
        last_notified: user.last_notified_at,
        last_review,
        now,
    });
    match action {
        Action::Nothing => {}
        Action::Arm => {
            sqlx::query("UPDATE users SET notify_armed = 1 WHERE id = ?")
                .bind(user.id)
                .execute(&state.db)
                .await?;
        }
        Action::Send => {
            let report = send_to_user(
                state,
                user.id,
                &Notification {
                    title: "Memo".into(),
                    body: reminder_text(due),
                    url: "/?tab=review".into(),
                    tag: "memo-reminder".into(),
                },
            )
            .await?;
            tracing::info!(
                user_id = user.id,
                due,
                sent = report.sent,
                removed = report.removed,
                failed = report.failed.len(),
                "reminder"
            );
            // Disarm even if every device failed, so a broken subscription
            // isn't retried every minute; it is retried after REPEAT_AFTER.
            sqlx::query("UPDATE users SET notify_armed = 0, last_notified_at = ? WHERE id = ?")
                .bind(now)
                .bind(user.id)
                .execute(&state.db)
                .await?;
        }
    }
    Ok(())
}

pub fn spawn_notifier(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(TICK);
        loop {
            ticker.tick().await;
            if let Err(e) = run_reminders(&state, Utc::now()).await {
                tracing::warn!("notifier: {e:#}");
            }
        }
    });
}

// ---------------------------------------------------------------- routes

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/push/key", get(public_key))
        .route("/push/subscribe", post(subscribe))
        .route("/push/unsubscribe", post(unsubscribe))
        .route("/push/test", post(test))
        .route("/push/status", post(status))
}

async fn public_key(State(state): State<AppState>, _user: AuthUser) -> Json<Value> {
    Json(json!({ "public_key": state.push.public_key() }))
}

/// `PushSubscription.toJSON()` as the browser produces it.
#[derive(Deserialize)]
struct SubscriptionIn {
    endpoint: String,
    keys: Keys,
}

#[derive(Deserialize)]
struct Keys {
    p256dh: String,
    auth: String,
}

fn check_endpoint(endpoint: &str) -> AppResult<()> {
    let uri: axum::http::Uri = endpoint
        .parse()
        .map_err(|_| AppError::BadRequest("endpoint is not a URL".into()))?;
    let host = uri.host().unwrap_or_default();
    let known = PUSH_HOST_SUFFIXES
        .iter()
        .any(|s| host == *s || host.ends_with(&format!(".{s}")));
    if uri.scheme_str() != Some("https") || !known {
        return Err(AppError::BadRequest(format!(
            "unsupported push service `{host}`"
        )));
    }
    Ok(())
}

async fn subscribe(
    State(state): State<AppState>,
    user: AuthUser,
    headers: HeaderMap,
    Json(body): Json<SubscriptionIn>,
) -> AppResult<Json<Value>> {
    check_endpoint(&body.endpoint)?;
    // Catch malformed keys now rather than at the first reminder.
    build_request(
        &state.push.key,
        &state.push.subject,
        &Subscription {
            endpoint: body.endpoint.clone(),
            p256dh: body.keys.p256dh.clone(),
            auth: body.keys.auth.clone(),
        },
        b"",
    )
    .map_err(|e| AppError::BadRequest(format!("invalid subscription: {e}")))?;

    let user_agent = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    // A device that signs in as someone else moves to that user.
    sqlx::query(
        r#"INSERT INTO push_subscriptions (endpoint, user_id, p256dh, auth, user_agent, created_at)
           VALUES (?, ?, ?, ?, ?, ?)
           ON CONFLICT (endpoint) DO UPDATE SET
             user_id = excluded.user_id, p256dh = excluded.p256dh, auth = excluded.auth,
             user_agent = excluded.user_agent, last_error = NULL"#,
    )
    .bind(&body.endpoint)
    .bind(user.id)
    .bind(&body.keys.p256dh)
    .bind(&body.keys.auth)
    .bind(user_agent)
    .bind(Utc::now())
    .execute(&state.db)
    .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct UnsubscribeIn {
    endpoint: String,
}

async fn unsubscribe(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<UnsubscribeIn>,
) -> AppResult<Json<Value>> {
    sqlx::query("DELETE FROM push_subscriptions WHERE endpoint = ? AND user_id = ?")
        .bind(&body.endpoint)
        .bind(user.id)
        .execute(&state.db)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct StatusIn {
    /// This device's subscription endpoint, if the browser has one.
    endpoint: Option<String>,
}

/// Whether this device's subscription is registered, and how many devices
/// get reminders.
async fn status(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<StatusIn>,
) -> AppResult<Json<Value>> {
    let devices: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM push_subscriptions WHERE user_id = ?")
            .bind(user.id)
            .fetch_one(&state.db)
            .await?;
    let this_device = match &body.endpoint {
        Some(endpoint) => sqlx::query_scalar::<_, i64>(
            "SELECT 1 FROM push_subscriptions WHERE user_id = ? AND endpoint = ?",
        )
        .bind(user.id)
        .bind(endpoint)
        .fetch_optional(&state.db)
        .await?
        .is_some(),
        None => false,
    };
    Ok(Json(
        json!({ "devices": devices, "this_device": this_device }),
    ))
}

/// Sends a notification with the current counts to every device now.
async fn test(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<SendReport>> {
    let now = Utc::now();
    let due = due_count(&state.db, user.id, now).await?;
    let body = if due == 0 {
        "Notifications work. Nothing is due right now.".to_string()
    } else {
        reminder_text(due)
    };
    let report = send_to_user(
        &state,
        user.id,
        &Notification {
            title: "Memo".into(),
            body,
            url: "/?tab=review".into(),
            tag: "memo-test".into(),
        },
    )
    .await?;
    Ok(Json(report))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn inputs(count: i64, armed: bool) -> Inputs {
        Inputs {
            count,
            threshold: 10,
            armed,
            quiet: false,
            last_notified: None,
            last_review: None,
            now: utc("2026-11-14T12:00:00Z"),
        }
    }

    #[test]
    fn pings_once_per_crossing() {
        assert_eq!(decide(&inputs(9, true)), Action::Nothing);
        assert_eq!(decide(&inputs(10, true)), Action::Send);
        // Still above after a ping: quiet until it drops below.
        let after = Inputs {
            last_notified: Some(utc("2026-11-14T11:00:00Z")),
            ..inputs(30, false)
        };
        assert_eq!(decide(&after), Action::Nothing);
        assert_eq!(decide(&inputs(3, false)), Action::Arm);
        // Left alone for a day: nudge again.
        let stale = Inputs {
            last_notified: Some(utc("2026-11-13T11:00:00Z")),
            ..inputs(30, false)
        };
        assert_eq!(decide(&stale), Action::Send);
    }

    #[test]
    fn holds_during_quiet_hours_and_sessions() {
        assert_eq!(
            decide(&Inputs {
                quiet: true,
                ..inputs(20, true)
            }),
            Action::Nothing
        );
        let mid = Inputs {
            last_review: Some(utc("2026-11-14T11:50:00Z")),
            ..inputs(20, true)
        };
        assert_eq!(decide(&mid), Action::Nothing);
        let later = Inputs {
            last_review: Some(utc("2026-11-14T11:40:00Z")),
            ..inputs(20, true)
        };
        assert_eq!(decide(&later), Action::Send);
    }

    #[test]
    fn quiet_window_wraps_midnight() {
        let paris: Tz = "Europe/Paris".parse().unwrap();
        // 22:00-08:00 Paris; November is UTC+1.
        assert!(is_quiet(utc("2026-11-14T22:30:00Z"), paris, 1320, 480));
        assert!(is_quiet(utc("2026-11-14T06:59:00Z"), paris, 1320, 480));
        assert!(!is_quiet(utc("2026-11-14T07:00:00Z"), paris, 1320, 480));
        assert!(!is_quiet(utc("2026-11-14T20:59:00Z"), paris, 1320, 480));
        assert!(!is_quiet(utc("2026-11-14T03:00:00Z"), paris, 600, 600));
    }

    #[test]
    fn text() {
        assert_eq!(reminder_text(1), "1 card to review.");
        assert_eq!(reminder_text(12), "12 cards to review.");
    }

    #[test]
    fn endpoints() {
        assert!(check_endpoint("https://fcm.googleapis.com/fcm/send/abc").is_ok());
        assert!(check_endpoint("https://web.push.apple.com/QG3k").is_ok());
        assert!(check_endpoint("https://updates.push.services.mozilla.com/wpush/v2/x").is_ok());
        assert!(check_endpoint("http://fcm.googleapis.com/x").is_err());
        assert!(check_endpoint("https://evil-push.apple.com.example/x").is_err());
        assert!(check_endpoint("https://127.0.0.1/x").is_err());
    }

    #[test]
    fn builds_encrypted_request() {
        let key = ES256KeyPair::generate();
        let ua = p256::SecretKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
        let sub = Subscription {
            endpoint: "https://fcm.googleapis.com/fcm/send/abc".into(),
            p256dh: B64.encode(ua.public_key().to_sec1_bytes()),
            auth: B64.encode([7u8; 16]),
        };
        let req = build_request(&key, "mailto:a@example.com", &sub, b"{}").unwrap();
        assert!(
            req.headers()["authorization"]
                .to_str()
                .unwrap()
                .starts_with("vapid t=")
        );
        assert_eq!(req.headers()["content-encoding"], "aes128gcm");
    }
}
