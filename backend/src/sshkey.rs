//! SSH deploy keys: validate pasted keys, generate new ones, and write them
//! to disk for `ssh -i`.

use std::path::{Path, PathBuf};

use ssh_key::rand_core::OsRng;
use ssh_key::{Algorithm, LineEnding, PrivateKey};

pub struct KeyPair {
    /// OpenSSH private key, newline-terminated.
    pub private: String,
    /// `ssh-ed25519 AAAA... memo` line to paste into GitHub.
    pub public: String,
}

/// Check that a pasted key is an unencrypted OpenSSH private key and derive
/// its public half.
pub fn parse(pasted: &str) -> Result<KeyPair, String> {
    let text = normalize(pasted);
    let key = PrivateKey::from_openssh(&text).map_err(|_| {
        "not an OpenSSH private key (expected -----BEGIN OPENSSH PRIVATE KEY-----)".to_string()
    })?;
    if key.is_encrypted() {
        return Err("the key has a passphrase; use a deploy key without one".into());
    }
    let public = key
        .public_key()
        .to_openssh()
        .map_err(|e| format!("reading public key: {e}"))?;
    Ok(KeyPair {
        private: format!("{text}\n"),
        public,
    })
}

/// Re-wrap the base64 body at 70 columns, which is what OpenSSH writes and
/// what the parser insists on. Keys pasted through a browser or produced by
/// other tools (64 columns) otherwise fail to parse.
fn normalize(pasted: &str) -> String {
    const BEGIN: &str = "-----BEGIN OPENSSH PRIVATE KEY-----";
    const END: &str = "-----END OPENSSH PRIVATE KEY-----";
    let text = pasted.trim();
    let (Some(start), Some(end)) = (text.find(BEGIN), text.find(END)) else {
        return text.to_string();
    };
    let body: String = text[start + BEGIN.len()..end]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let mut out = String::from(BEGIN);
    for chunk in body.as_bytes().chunks(70) {
        out.push('\n');
        out.push_str(std::str::from_utf8(chunk).expect("ascii"));
    }
    out.push('\n');
    out.push_str(END);
    out
}

/// A fresh Ed25519 key pair.
pub fn generate(comment: &str) -> anyhow::Result<KeyPair> {
    let mut key = PrivateKey::random(&mut OsRng, Algorithm::Ed25519)?;
    key.set_comment(comment);
    Ok(KeyPair {
        private: key.to_openssh(LineEnding::LF)?.to_string(),
        public: key.public_key().to_openssh()?,
    })
}

/// Write the key where `ssh -i` can use it (it refuses group/world-readable
/// keys). Returns (key file, known_hosts file).
pub fn write_key_file(
    data_dir: &Path,
    user_id: i64,
    private: &str,
) -> anyhow::Result<(PathBuf, PathBuf)> {
    let dir = data_dir.join("ssh");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{user_id}.key"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(0o600);
        // Tighten an existing file too.
        if path.exists() {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    use std::io::Write;
    options.open(&path)?.write_all(private.as_bytes())?;
    Ok((path, dir.join("known_hosts")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_keys_round_trip() {
        let pair = generate("memo-test").unwrap();
        assert!(pair.public.starts_with("ssh-ed25519 "));
        assert!(pair.public.ends_with(" memo-test"));
        let parsed = parse(&pair.private).unwrap();
        assert_eq!(parsed.public, pair.public);
    }

    #[test]
    fn accepts_other_line_widths() {
        let pair = generate("x").unwrap();
        let body: String = pair
            .private
            .lines()
            .filter(|l| !l.starts_with("-----"))
            .collect();
        let rewrapped: Vec<String> = body
            .as_bytes()
            .chunks(64)
            .map(|c| String::from_utf8(c.to_vec()).unwrap())
            .collect();
        let pasted = format!(
            "\r\n-----BEGIN OPENSSH PRIVATE KEY-----\r\n{}\r\n-----END OPENSSH PRIVATE KEY-----\r\n\r\n",
            rewrapped.join("\r\n")
        );
        assert_eq!(parse(&pasted).unwrap().public, pair.public);
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse("ssh-ed25519 AAAA this is a public key").is_err());
    }
}
