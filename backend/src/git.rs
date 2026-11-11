//! Read-only access to a user's content repository.
//!
//! Each user gets a bare repository under `<data_dir>/repos/<user_id>.git`.
//! A sync fetches the configured branch into a private ref and reads the
//! Markdown blobs straight out of the object database; there is no working
//! tree and nothing is ever pushed.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use anyhow::Context;
use gix::bstr::ByteSlice;
use gix::remote::Direction;

const TIP_REF: &str = "refs/memo/tip";

pub struct Snapshot {
    pub commit: String,
    /// (path, contents) of every `*.md` file outside hidden directories.
    pub files: Vec<(String, String)>,
    /// Markdown files that could not be read as UTF-8.
    pub non_utf8: Vec<String>,
}

pub struct RemoteSpec<'a> {
    pub url: &'a str,
    pub branch: Option<&'a str>,
    /// HTTPS token, sent as the password with username `x-access-token`
    /// (works for GitHub, and for GitLab/Gitea personal access tokens).
    pub token: Option<&'a str>,
    /// For SSH URLs: authenticate with this deploy key only.
    pub ssh: Option<SshAuth<'a>>,
}

pub struct SshAuth<'a> {
    /// Unencrypted OpenSSH private key file, mode 0600.
    pub key_file: &'a Path,
    /// Memo's own known_hosts. Host keys are trusted on first use.
    pub known_hosts: &'a Path,
}

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

/// Blocking: call from `spawn_blocking`.
pub fn fetch_snapshot(repo_dir: &Path, remote: &RemoteSpec<'_>) -> anyhow::Result<Snapshot> {
    let mut repo = if repo_dir.exists() {
        gix::open(repo_dir).context("opening local mirror")?
    } else {
        std::fs::create_dir_all(repo_dir)?;
        gix::init_bare(repo_dir).context("creating local mirror")?
    };

    if let Some(ssh) = &remote.ssh {
        // gix shells out to `ssh`; point it at the deploy key and nothing else
        // (no agent keys, no prompts).
        let command = format!(
            "ssh -i {} -o IdentitiesOnly=yes -o BatchMode=yes -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile={}",
            shell_quote(ssh.key_file),
            shell_quote(ssh.known_hosts),
        );
        let mut config = repo.config_snapshot_mut();
        config.set_value(&gix::config::tree::Core::SSH_COMMAND, command.as_str())?;
        config.set_value(&gix::config::tree::Ssh::VARIANT, "ssh")?;
        config.commit()?;
    }

    let source = match remote.branch {
        Some(b) if !b.is_empty() => format!("refs/heads/{b}"),
        _ => "HEAD".to_string(),
    };
    let refspec = format!("+{source}:{TIP_REF}");

    let remote_handle = repo
        .remote_at(remote.url)
        .context("invalid repository URL")?
        .with_refspecs([refspec.as_str()], Direction::Fetch)?
        .with_fetch_tags(gix::remote::fetch::Tags::None);

    let mut connection = remote_handle
        .connect(Direction::Fetch)
        .context("connecting to remote")?;
    if let Some(token) = remote.token.map(str::to_owned) {
        connection.set_credentials(move |action| match action {
            gix::credentials::helper::Action::Get(ctx) => {
                Ok(Some(gix::credentials::protocol::Outcome {
                    identity: gix::sec::identity::Account {
                        username: "x-access-token".into(),
                        password: token.clone(),
                        oauth_refresh_token: None,
                    },
                    next: ctx.into(),
                }))
            }
            _ => Ok(None),
        });
    }

    let interrupt = AtomicBool::new(false);
    connection
        .prepare_fetch(gix::progress::Discard, Default::default())
        .context("negotiating fetch")?
        .receive(gix::progress::Discard, &interrupt)
        .context("fetching")?;

    let mut tip = repo
        .find_reference(TIP_REF)
        .with_context(|| format!("branch `{source}` not found on remote"))?;
    let commit = tip.peel_to_commit().context("tip is not a commit")?;
    let tree = commit.tree()?;

    let mut recorder = gix::traverse::tree::Recorder::default();
    tree.traverse().breadthfirst(&mut recorder)?;

    let mut files = Vec::new();
    let mut non_utf8 = Vec::new();
    for entry in recorder.records {
        if !entry.mode.is_blob() {
            continue;
        }
        let path = entry.filepath.to_str_lossy().into_owned();
        if !path.to_ascii_lowercase().ends_with(".md")
            || path.split('/').any(|c| c.starts_with('.'))
        {
            continue;
        }
        let object = repo.find_object(entry.oid)?;
        match String::from_utf8(object.data.clone()) {
            Ok(text) => files.push((path, text)),
            Err(_) => non_utf8.push(path),
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    Ok(Snapshot {
        commit: commit.id.to_string(),
        files,
        non_utf8,
    })
}
