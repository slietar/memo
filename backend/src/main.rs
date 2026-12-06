mod api;
mod auth;
mod collections;
mod entry;
mod error;
mod git;
mod push;
mod scheduler;
mod sshkey;
mod state;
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
    /// Create a user. Reads the password from MEMO_PASSWORD or prompts on stdin.
    Add { username: String },
    /// Set a user's password.
    Passwd { username: String },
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
    let state = AppState::new(db, cli.data_dir.clone(), push);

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

fn read_password() -> anyhow::Result<String> {
    if let Ok(p) = std::env::var("MEMO_PASSWORD") {
        return Ok(p);
    }
    eprint!("Password: ");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let password = line.trim_end_matches(['\r', '\n']).to_string();
    anyhow::ensure!(
        password.len() >= 8,
        "password must be at least 8 characters"
    );
    Ok(password)
}

async fn user_command(state: &AppState, command: UserCommand) -> anyhow::Result<()> {
    match command {
        UserCommand::Add { username } => {
            let hash = auth::hash_password(&read_password()?)?;
            sqlx::query("INSERT INTO users (username, password_hash) VALUES (?, ?)")
                .bind(&username)
                .bind(hash)
                .execute(&state.db)
                .await
                .with_context(|| format!("creating `{username}` (does it already exist?)"))?;
            println!("created {username}");
        }
        UserCommand::Passwd { username } => {
            let id = user_id(state, &username).await?;
            let hash = auth::hash_password(&read_password()?)?;
            sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
                .bind(hash)
                .bind(id)
                .execute(&state.db)
                .await?;
            sqlx::query("DELETE FROM sessions WHERE user_id = ?")
                .bind(id)
                .execute(&state.db)
                .await?;
            println!("password updated; existing sessions signed out");
        }
        UserCommand::List => {
            let users: Vec<(String, Option<String>)> = sqlx::query_as(
                "SELECT u.username, r.url FROM users u LEFT JOIN repos r ON r.user_id = u.id ORDER BY u.username",
            )
            .fetch_all(&state.db)
            .await?;
            for (name, url) in users {
                println!("{name}\t{}", url.unwrap_or_else(|| "(no repo)".into()));
            }
        }
    }
    Ok(())
}
