mod api;
mod auth;
mod collections;
mod entry;
mod error;
mod git;
mod github;
mod push;
mod scheduler;
mod state;
mod stats;
mod sync;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;

use anyhow::Context;
use axum::Router;
use clap::{Parser, Subcommand};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::state::AppState;

#[derive(Parser)]
#[command(
    name = "memo-server",
    about = "Memo: spaced repetition over Markdown in Git"
)]
struct Cli {
    /// Where the SQLite database and repo mirrors live.
    #[arg(long, env = "MEMO_DATA_DIR", default_value = "./data", global = true)]
    data_dir: PathBuf,

    /// Contact sent to push services with every notification (VAPID `sub`):
    /// a `mailto:` or `https:` URL. Apple rejects placeholder domains.
    #[arg(
        long,
        env = "MEMO_VAPID_SUBJECT",
        default_value = "https://github.com/slietar/memo",
        global = true
    )]
    vapid_subject: String,

    /// Client ID of the GitHub OAuth app used to sign in.
    #[arg(long, env = "MEMO_GITHUB_CLIENT_ID", global = true)]
    github_client_id: Option<String>,

    /// Client secret of the GitHub OAuth app.
    #[arg(
        long,
        env = "MEMO_GITHUB_CLIENT_SECRET",
        global = true,
        hide_env_values = true
    )]
    github_client_secret: Option<String>,

    /// For a GitHub App: its URL name (github.com/apps/<slug>), to link users
    /// to the page where they choose which repos it can read.
    #[arg(long, env = "MEMO_GITHUB_APP_SLUG", global = true)]
    github_app_slug: Option<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the HTTP server.
    Serve {
        #[arg(long, env = "MEMO_LISTEN", default_value = "127.0.0.1:3000")]
        listen: SocketAddr,
        /// Built frontend to serve at `/` (e.g. ../frontend/dist).
        #[arg(long, env = "MEMO_STATIC_DIR")]
        static_dir: Option<PathBuf>,
        /// Minutes between automatic syncs of every repo; 0 disables.
        #[arg(long, env = "MEMO_SYNC_INTERVAL_MINUTES", default_value_t = 30)]
        sync_interval_minutes: u64,
    },
    /// Manage users.
    User {
        #[command(subcommand)]
        command: UserCommand,
    },
    /// Sync one user's repo now and print the report.
    Sync { username: String },
}

#[derive(Subcommand)]
enum UserCommand {
    /// Allow a GitHub account to sign in, as a new user named after it.
    Add { github_login: String },
    /// Let an existing user sign in with a different GitHub account. Signs
    /// out their sessions.
    Github {
        username: String,
        github_login: String,
    },
    /// List users.
    List,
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
    std::fs::create_dir_all(&cli.data_dir)
        .with_context(|| format!("creating {}", cli.data_dir.display()))?;
    let db = open_db(&cli.data_dir).await?;
    let push = push::Push::load(&db, cli.vapid_subject.clone()).await?;
    // compose.yaml passes unset variables as empty strings.
    let non_empty = |v: Option<String>| v.filter(|v| !v.trim().is_empty());
    let github = match (
        non_empty(cli.github_client_id),
        non_empty(cli.github_client_secret),
    ) {
        (Some(id), Some(secret)) => Some(github::GitHubOAuth::new(
            id,
            secret,
            non_empty(cli.github_app_slug),
        )?),
        (None, None) => None,
        _ => anyhow::bail!("set both MEMO_GITHUB_CLIENT_ID and MEMO_GITHUB_CLIENT_SECRET"),
    };
    if github.is_none() && matches!(cli.command, Command::Serve { .. }) {
        tracing::warn!(
            "MEMO_GITHUB_CLIENT_ID and MEMO_GITHUB_CLIENT_SECRET are not set: nobody can sign in"
        );
    }
    let state = AppState::new(db, cli.data_dir.clone(), push, github);

    // Deploy keys from before GitHub sign-in: nothing reads them any more.
    let old_keys = cli.data_dir.join("ssh");
    if matches!(cli.command, Command::Serve { .. }) && old_keys.exists() {
        std::fs::remove_dir_all(&old_keys)
            .with_context(|| format!("removing old deploy keys in {}", old_keys.display()))?;
        tracing::info!("removed old deploy keys from {}", old_keys.display());
    }

    match cli.command {
        Command::Serve {
            listen,
            static_dir,
            sync_interval_minutes,
        } => {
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
        }
        Command::User { command } => user_command(&state, command).await?,
        Command::Sync { username } => {
            let id = user_id(&state, &username).await?;
            let report = sync::sync_user(&state, id).await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
    }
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

async fn user_id(state: &AppState, username: &str) -> anyhow::Result<i64> {
    sqlx::query_scalar("SELECT id FROM users WHERE username = ?")
        .bind(username)
        .fetch_optional(&state.db)
        .await?
        .with_context(|| format!("no user `{username}`"))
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

async fn user_command(state: &AppState, command: UserCommand) -> anyhow::Result<()> {
    match command {
        UserCommand::Add { github_login } => {
            check_github_login(&github_login)?;
            sqlx::query("INSERT INTO users (username, github_login) VALUES (?, ?)")
                .bind(&github_login)
                .bind(&github_login)
                .execute(&state.db)
                .await
                .with_context(|| format!("creating `{github_login}` (does it already exist?)"))?;
            println!("created {github_login}; they can now sign in with GitHub");
        }
        UserCommand::Github {
            username,
            github_login,
        } => {
            check_github_login(&github_login)?;
            let id = user_id(state, &username).await?;
            // The id is filled in again by the next sign-in.
            sqlx::query("UPDATE users SET github_login = ?, github_id = NULL WHERE id = ?")
                .bind(&github_login)
                .bind(id)
                .execute(&state.db)
                .await
                .with_context(|| format!("`{github_login}` is already another user's"))?;
            sqlx::query("DELETE FROM sessions WHERE user_id = ?")
                .bind(id)
                .execute(&state.db)
                .await?;
            println!(
                "{username} now signs in as GitHub user {github_login}; existing sessions signed out"
            );
        }
        UserCommand::List => {
            let users: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
                "SELECT u.username, u.github_login, r.full_name FROM users u LEFT JOIN repos r ON r.user_id = u.id ORDER BY u.username",
            )
            .fetch_all(&state.db)
            .await?;
            for (name, github, url) in users {
                println!(
                    "{name}\tgithub:{}\t{}",
                    github.unwrap_or_else(|| "(none)".into()),
                    url.unwrap_or_else(|| "(no repo)".into())
                );
            }
        }
    }
    Ok(())
}
