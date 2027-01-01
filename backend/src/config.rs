//! The optional TOML configuration file (`--config`). Every value in it can
//! also be given as a flag or environment variable, which take precedence.
//!
//! ```toml
//! dataDir = "/var/lib/memo"
//! vapidSubject = "https://memo.example.com"
//!
//! [github]
//! clientId = "Iv23..."
//! clientSecret = { file = "/run/secrets/memo-github-client-secret" }
//! appSlug = "my-memo"
//!
//! [users.simon]
//! github = "slietar"
//! ```

use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
    pub data_dir: Option<PathBuf>,
    pub vapid_subject: Option<String>,
    pub listen: Option<SocketAddr>,
    pub static_dir: Option<PathBuf>,
    pub sync_interval_minutes: Option<u64>,
    #[serde(default)]
    pub github: GitHub,
    /// Everyone who can sign in (see `users.rs`).
    pub users: Option<crate::users::Users>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GitHub {
    pub client_id: Option<String>,
    pub client_secret: Option<Secret>,
    pub app_slug: Option<String>,
}

impl Config {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }
}

/// A secret given either inline (`key = "..."`) or as a file to read it from
/// (`key = { file = "..." }`). Files are read while the config is loaded.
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
#[serde(untagged)]
enum SecretSource {
    Value(String),
    File(SecretFile),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretFile {
    file: PathBuf,
}

impl TryFrom<SecretSource> for Secret {
    type Error = String;

    fn try_from(source: SecretSource) -> Result<Self, Self::Error> {
        match source {
            SecretSource::Value(value) => Ok(Secret(value)),
            SecretSource::File(SecretFile { file }) => std::fs::read_to_string(&file)
                .map(|value| Secret(value.trim_end_matches('\n').to_owned()))
                .map_err(|err| format!("failed to read secret file {}: {err}", file.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_inline_and_file_secrets() {
        let dir = std::env::temp_dir().join(format!("memo-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let secret = dir.join("secret");
        std::fs::write(&secret, "from-file\n").unwrap();

        let config: Config = toml::from_str(&format!(
            r#"
            dataDir = "/var/lib/memo"
            listen = "127.0.0.1:4000"
            syncIntervalMinutes = 0

            [users.simon]
            github = "slietar"

            [github]
            clientId = "id"
            clientSecret = {{ file = "{}" }}
            "#,
            secret.display()
        ))
        .unwrap();
        assert_eq!(config.data_dir, Some(PathBuf::from("/var/lib/memo")));
        assert_eq!(config.listen, Some("127.0.0.1:4000".parse().unwrap()));
        assert_eq!(config.sync_interval_minutes, Some(0));
        assert_eq!(config.github.client_id.as_deref(), Some("id"));
        assert_eq!(config.github.client_secret.unwrap().expose(), "from-file");
        assert_eq!(config.users.unwrap()["simon"].github, "slietar");

        let inline: Config = toml::from_str(r#"github.clientSecret = "inline""#).unwrap();
        assert_eq!(inline.github.client_secret.unwrap().expose(), "inline");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_unknown_keys_and_missing_files() {
        assert!(toml::from_str::<Config>("dataDirectory = \"x\"").is_err());
        let missing = toml::from_str::<Config>(
            r#"github.clientSecret = { file = "/nonexistent/memo-secret" }"#,
        )
        .unwrap_err();
        assert!(missing.to_string().contains("/nonexistent/memo-secret"));
    }
}
