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
    /// TOML configuration file (see config.rs for its keys).
    #[arg(long)]
    config: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "memo_server=info,tower_http=info".into()),
        )
        .init();

    // reqwest (ours and gix's) uses rustls without a built-in crypto
    // provider, which saves compiling AWS-LC: use ring.
    rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| anyhow::anyhow!("a rustls crypto provider is already installed"))?;

    let cli = Cli::parse();
    let Config {
        data_dir,
        listen,
        static_dir,
        sync_interval_minutes,
        vapid_subject,
        github,
        users,
    } = Config::load(&cli.config)?;

    std::fs::create_dir_all(&data_dir)
        .with_context(|| format!("creating {}", data_dir.display()))?;
    let db = open_db(&data_dir).await?;
    users::apply(&db, &users).await?;
    let push = push::Push::load(&db, vapid_subject).await?;
    let github = match github {
        Some(gh) => Some(github::GitHubOAuth::new(
            gh.client_id,
            gh.client_secret.expose(),
            gh.app_slug,
        )?),
        None => {
            tracing::warn!("no `github` app configured: nobody can sign in");
            None
        }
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
