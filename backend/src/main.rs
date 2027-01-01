mod api;
mod auth;
mod collections;
mod config;
mod entry;
mod error;
mod git;
mod github;
mod push;
mod scheduler;
mod state;
mod stats;
mod sync;
mod users;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;

use anyhow::Context;
use axum::Router;
use clap::Parser;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::config::Config;
use crate::state::AppState;

#[derive(Parser)]
#[command(
    name = "memo-server",
    about = "Memo: spaced repetition over Markdown in Git"
)]
struct Cli {
    /// TOML configuration file. Flags and environment variables override it.
    #[arg(long, env = "MEMO_CONFIG")]
    config: Option<PathBuf>,

    /// Where the SQLite database and repo mirrors live [default: ./data].
    #[arg(long, env = "MEMO_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// [default: 127.0.0.1:3000]
    #[arg(long, env = "MEMO_LISTEN")]
    listen: Option<SocketAddr>,

    /// Built frontend to serve at `/` (e.g. ../frontend/dist).
    #[arg(long, env = "MEMO_STATIC_DIR")]
    static_dir: Option<PathBuf>,

    /// Minutes between automatic syncs of every repo; 0 disables
    /// [default: 30].
    #[arg(long, env = "MEMO_SYNC_INTERVAL_MINUTES")]
    sync_interval_minutes: Option<u64>,

    /// Contact sent to push services with every notification (VAPID `sub`):
    /// a `mailto:` or `https:` URL. Apple rejects placeholder domains
    /// [default: https://github.com/slietar/memo].
    #[arg(long, env = "MEMO_VAPID_SUBJECT")]
    vapid_subject: Option<String>,

    /// Client ID of the GitHub OAuth app used to sign in.
    #[arg(long, env = "MEMO_GITHUB_CLIENT_ID")]
    github_client_id: Option<String>,

    /// Client secret of the GitHub OAuth app.
    #[arg(long, env = "MEMO_GITHUB_CLIENT_SECRET", hide_env_values = true)]
    github_client_secret: Option<String>,

    /// For a GitHub App: its URL name (github.com/apps/<slug>), to link users
    /// to the page where they choose which repos it can read.
    #[arg(long, env = "MEMO_GITHUB_APP_SLUG")]
    github_app_slug: Option<String>,

    /// Everyone who can sign in, replacing `users` of the config:
    /// comma-separated `username=github-login`, or `github-login` for a user
    /// named after it. Users left out are signed out; their data is kept.
    #[arg(long, env = "MEMO_USERS")]
    users: Option<String>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "memo_server=info,tower_http=info".into()),
        )
        .init();

    let cli = Cli::parse();
    let config = match &cli.config {
        Some(path) => Config::load(path)?,
        None => Config::default(),
    };
    // compose.yaml passes unset variables as empty strings.
    let non_empty = |v: Option<String>| v.filter(|v| !v.trim().is_empty());

    let data_dir = cli
        .data_dir
        .or(config.data_dir)
        .unwrap_or_else(|| "./data".into());
    let listen = cli
        .listen
        .or(config.listen)
        .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 3000)));
    let static_dir = cli.static_dir.or(config.static_dir);
    let sync_interval_minutes = cli
        .sync_interval_minutes
        .or(config.sync_interval_minutes)
        .unwrap_or(30);
    let vapid_subject = cli
        .vapid_subject
        .or(config.vapid_subject)
        .unwrap_or_else(|| "https://github.com/slietar/memo".into());
    let users = match non_empty(cli.users) {
        Some(list) => users::parse_list(&list).context("MEMO_USERS")?,
        None => config.users.unwrap_or_default(),
    };

    std::fs::create_dir_all(&data_dir)
        .with_context(|| format!("creating {}", data_dir.display()))?;
    let db = open_db(&data_dir).await?;
    users::apply(&db, &users).await?;
    let push = push::Push::load(&db, vapid_subject).await?;
    let github = match (
        non_empty(cli.github_client_id).or(config.github.client_id),
        non_empty(cli.github_client_secret)
            .or(config.github.client_secret.map(config::Secret::expose)),
    ) {
        (Some(id), Some(secret)) => Some(github::GitHubOAuth::new(
            id,
            secret,
            non_empty(cli.github_app_slug).or(config.github.app_slug),
        )?),
        (None, None) => {
            tracing::warn!("no GitHub client ID and secret: nobody can sign in");
            None
        }
        _ => anyhow::bail!(
            "set both the GitHub client ID and secret (MEMO_GITHUB_CLIENT_ID and MEMO_GITHUB_CLIENT_SECRET, or github.clientId and github.clientSecret)"
        ),
    };
    let state = AppState::new(db, data_dir.clone(), push, github);

    // Deploy keys from before GitHub sign-in: nothing reads them any more.
    let old_keys = data_dir.join("ssh");
    if old_keys.exists() {
        std::fs::remove_dir_all(&old_keys)
            .with_context(|| format!("removing old deploy keys in {}", old_keys.display()))?;
        tracing::info!("removed old deploy keys from {}", old_keys.display());
    }

    if sync_interval_minutes > 0 {
        sync::spawn_periodic(
            state.clone(),
            std::time::Duration::from_secs(sync_interval_minutes * 60),
        );
    }
    push::spawn_notifier(state.clone());
    let mut app = Router::new().nest("/api", api::router());
    if let Some(dir) = static_dir {
        // SPA: unknown paths fall back to index.html.
        let index = dir.join("index.html");
        app = app.fallback_service(ServeDir::new(&dir).fallback(ServeFile::new(index)));
    }
    let app = app.with_state(state).layer(TraceLayer::new_for_http());
    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!("listening on http://{listen}");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn open_db(data_dir: &std::path::Path) -> anyhow::Result<sqlx::SqlitePool> {
    let path = data_dir.join("memo.sqlite3");
    let options = SqliteConnectOptions::from_str(&format!("sqlite://{}", path.display()))?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(options)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}
