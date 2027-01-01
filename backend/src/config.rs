//! The TOML configuration file (`--config`), which holds every setting.
//!
//! ```toml
//! dataDir = "/var/lib/memo"
//! listen = "127.0.0.1:3000"
//! staticDir = "../frontend/dist"
//! vapidSubject = "https://memo.example.com"
//!
//! [github]
//! clientId = "Iv23..."
//! clientSecret = { file = "/run/secrets/memo-github-client-secret" }
//! appSlug = "my-memo"
//!
//! [users.simon]
//! githubUsername = "slietar"
//! ```

use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::Deserialize;

use crate::users::Users;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
    /// Where the SQLite database and repo mirrors live.
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// Built frontend to serve at `/`.
    pub static_dir: Option<PathBuf>,
    /// Minutes between automatic syncs of every repo; 0 disables.
    #[serde(default = "default_sync_interval_minutes")]
    pub sync_interval_minutes: u64,
    /// Contact sent to push services with every notification (VAPID `sub`):
    /// a `mailto:` or `https:` URL. Apple rejects placeholder domains.
    #[serde(default = "default_vapid_subject")]
    pub vapid_subject: String,
    /// GitHub App or OAuth app used to sign in. Without it, nobody can.
    pub github: Option<GitHub>,
    /// Everyone who can sign in (see `users.rs`).
    #[serde(default)]
    pub users: Users,
}

fn default_data_dir() -> PathBuf {
    "./data".into()
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 3000))
}

fn default_sync_interval_minutes() -> u64 {
    30
}

fn default_vapid_subject() -> String {
    "https://github.com/slietar/memo".into()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GitHub {
    pub client_id: String,
    pub client_secret: Secret,
    /// GitHub App only: its URL name (github.com/apps/<slug>), to link users
    /// to the page where they choose which repos it can read.
    pub app_slug: Option<String>,
}

impl Config {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }
}

/// A secret, given either as a file to read it from (`key = { file = "..." }`)
/// or inline (`key = { value = "..." }`). Files are read while the config is
/// loaded.
#[derive(Clone, Deserialize)]
#[serde(try_from = "SecretSource")]
pub struct Secret(String);

impl Secret {
    pub fn expose(self) -> String {
        self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

#[derive(Deserialize)]
#[serde(
    deny_unknown_fields,
    expecting = "a secret, either `{ file = \"...\" }` or `{ value = \"...\" }`"
)]
struct SecretSource {
    file: Option<PathBuf>,
    value: Option<String>,
}

impl TryFrom<SecretSource> for Secret {
    type Error = String;

    fn try_from(source: SecretSource) -> Result<Self, Self::Error> {
        match source {
            SecretSource {
                file: Some(file),
                value: None,
            } => std::fs::read_to_string(&file)
                .map(|value| Secret(value.trim_end_matches('\n').to_owned()))
                .map_err(|err| format!("failed to read secret file {}: {err}", file.display())),
            SecretSource {
                file: None,
                value: Some(value),
            } => Ok(Secret(value)),
            _ => Err("a secret is either `{ file = \"...\" }` or `{ value = \"...\" }`".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let config: Config = toml::from_str("").unwrap();
        assert_eq!(config.data_dir, PathBuf::from("./data"));
        assert_eq!(config.listen, default_listen());
        assert_eq!(config.sync_interval_minutes, 30);
        assert!(config.github.is_none());
        assert!(config.users.is_empty());
    }

    #[test]
    fn parses_file_and_value_secrets() {
        let dir = std::env::temp_dir().join(format!("memo-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let secret = dir.join("secret");
        std::fs::write(&secret, "from-file\n").unwrap();

        let config: Config = toml::from_str(&format!(
            r#"
            dataDir = "/var/lib/memo"
            listen = "127.0.0.1:4000"
            syncIntervalMinutes = 0

            [github]
            clientId = "id"
            clientSecret = {{ file = "{}" }}

            [users.simon]
            githubUsername = "slietar"
            "#,
            secret.display()
        ))
        .unwrap();
        assert_eq!(config.data_dir, PathBuf::from("/var/lib/memo"));
        assert_eq!(config.listen, "127.0.0.1:4000".parse().unwrap());
        assert_eq!(config.sync_interval_minutes, 0);
        let github = config.github.unwrap();
        assert_eq!(github.client_id, "id");
        assert_eq!(github.client_secret.expose(), "from-file");
        assert_eq!(config.users["simon"].github_username, "slietar");

        let inline: Config =
            toml::from_str(r#"github = { clientId = "id", clientSecret = { value = "inline" } }"#)
                .unwrap();
        assert_eq!(inline.github.unwrap().client_secret.expose(), "inline");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_bad_secrets_and_unknown_keys() {
        let secret = |s: &str| {
            toml::from_str::<Config>(&format!(
                "github = {{ clientId = \"id\", clientSecret = {s} }}"
            ))
            .unwrap_err()
            .to_string()
        };
        assert!(secret(r#""bare""#).contains("expected a secret, either"));
        assert!(secret("{}").contains("either"));
        assert!(secret(r#"{ file = "/a", value = "b" }"#).contains("either"));
        assert!(secret(r#"{ path = "/a" }"#).contains("unknown field"));
        assert!(
            secret(r#"{ file = "/nonexistent/memo-secret" }"#).contains("/nonexistent/memo-secret")
        );

        assert!(toml::from_str::<Config>("dataDirectory = \"x\"").is_err());
        assert!(toml::from_str::<Config>("[users.simon]\ngithub = \"x\"").is_err());
    }
}
