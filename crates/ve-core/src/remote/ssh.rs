//! SSH Remotes (ADR-0005): a folder on another machine, read through the system `ssh`.

use super::{Remote, RemoteKind};
use crate::index::SyncState;
use serde::{Deserialize, Serialize};

/// An SSH Remote: a folder on another machine, indexed over `ssh` without mounting it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SshRemote {
    /// `user@host` or an `~/.ssh/config` alias, as given to `ssh`.
    pub host: String,
    /// Absolute folder on the server.
    pub path: String,
}

impl SshRemote {
    /// A Remote from what the user typed. The host must be safe to hand to `ssh` as an argument
    /// and the path absolute (the server's shell would not expand `~` in quotes).
    pub fn new(host: &str, path: &str) -> Result<SshRemote, String> {
        let (host, path) = (host.trim(), path.trim());
        if host.is_empty() || host.starts_with('-') || host.contains(char::is_whitespace) {
            return Err("Host must be user@host or a name from ~/.ssh/config".into());
        }
        if !path.starts_with('/') {
            return Err("Path must be an absolute folder, such as /srv/backup".into());
        }
        let path = if path.len() > 1 { path.trim_end_matches('/') } else { path };
        Ok(SshRemote {
            host: host.into(),
            path: if path.is_empty() { "/".into() } else { path.into() },
        })
    }
}

impl RemoteKind for SshRemote {
    fn identity(&self) -> String {
        format!("ssh:{}:{}", self.host, self.path)
    }
    fn label(&self) -> String {
        format!("{}:{}", self.host, self.path)
    }
    fn kind(&self) -> &'static str {
        "SSH"
    }
    fn fs_type(&self) -> &'static str {
        "ssh"
    }
    fn to_remote(&self) -> Remote {
        Remote::Ssh(self.clone())
    }
    fn sync_state(&self) -> SyncState {
        SyncState::Ssh(self.clone())
    }
}
