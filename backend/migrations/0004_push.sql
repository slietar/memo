-- Web Push. The server's VAPID key pair is generated on first start and kept
-- here, because a new key would invalidate every existing subscription.
CREATE TABLE server_keys (
    name    TEXT PRIMARY KEY,
    value   TEXT NOT NULL
);

-- One row per browser or device that allowed notifications.
CREATE TABLE push_subscriptions (
    endpoint        TEXT    PRIMARY KEY,
    user_id         INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    p256dh          TEXT    NOT NULL,
    auth            TEXT    NOT NULL,
    user_agent      TEXT,
    created_at      TEXT    NOT NULL,
    last_success_at TEXT,
    last_error      TEXT
);
CREATE INDEX push_subscriptions_user ON push_subscriptions(user_id);

-- Backlog reminder: ping once `notify_threshold` cards are due. New cards
-- only count when `notify_include_new` is set, since they are always
-- available up to the daily quota and would otherwise trigger every day.
ALTER TABLE users ADD COLUMN notify_enabled     INTEGER NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN notify_threshold   INTEGER NOT NULL DEFAULT 10;
ALTER TABLE users ADD COLUMN notify_include_new INTEGER NOT NULL DEFAULT 0;
-- Quiet hours, in minutes after local midnight; the window may wrap past
-- midnight. Equal values mean no quiet hours.
ALTER TABLE users ADD COLUMN quiet_start        INTEGER NOT NULL DEFAULT 1320;
ALTER TABLE users ADD COLUMN quiet_end          INTEGER NOT NULL DEFAULT 480;
-- IANA name sent by the browser, e.g. "Europe/Paris".
ALTER TABLE users ADD COLUMN timezone           TEXT    NOT NULL DEFAULT 'UTC';
-- Set once the count drops below the threshold, cleared by a notification:
-- one ping per crossing, not one per minute while the backlog stays high.
ALTER TABLE users ADD COLUMN notify_armed       INTEGER NOT NULL DEFAULT 1;
ALTER TABLE users ADD COLUMN last_notified_at   TEXT;
