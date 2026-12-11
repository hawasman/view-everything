//! FTP Remotes: a folder on an FTP server, listed in passive mode, over FTPS unless the user chose plain FTP.

use super::{Remote, RemoteKind};
use crate::index::SyncState;
use serde::{Deserialize, Serialize};

/// How an FTP Remote secures the connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FtpTls {
    /// Explicit FTPS (`AUTH TLS`): a server that will not secure the connection is refused.
    #[default]
    Explicit,
    /// Plain FTP, chosen on purpose: the password crosses the network in clear text.
    Plain,
}

/// An FTP Remote: a folder on an FTP server, listed in passive mode. It holds no password: that
/// is in the OS keyring, under the Remote's identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FtpRemote {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Absolute folder on the server.
    pub path: String,
    #[serde(default)]
    pub tls: FtpTls,
}

impl FtpRemote {
    /// A Remote from what the user typed. An empty path is the server's root.
    pub fn new(host: &str, port: u16, user: &str, path: &str, tls: FtpTls) -> Result<FtpRemote, String> {
        let (host, user, path) = (host.trim(), user.trim(), path.trim());
        if host.is_empty() || host.contains(|c: char| c.is_whitespace() || "/@".contains(c)) {
            return Err("Host must be a host name or address, such as ftp.example.com".into());
        }
        if port == 0 {
            return Err("Port must be 1 to 65535 (FTP is usually 21)".into());
        }
        if user.is_empty() || user.contains(|c: char| c.is_whitespace() || "/@:".contains(c)) {
            return Err("User is required (anonymous for a public server)".into());
        }
        if !path.is_empty() && !path.starts_with('/') {
            return Err("Path must be an absolute folder, such as /pub".into());
        }
        let path = path.trim_end_matches('/');
        Ok(FtpRemote {
            host: host.into(),
            port,
            user: user.into(),
            path: if path.is_empty() { "/".into() } else { path.into() },
            tls,
        })
    }

    /// A public server: it needs no password in the keyring.
    pub fn is_anonymous(&self) -> bool {
        matches!(self.user.as_str(), "anonymous" | "ftp")
    }

    /// `ftp://user@host:port/path`: the same Location wherever it is listed.
    pub fn identity(&self) -> String {
        format!("ftp://{}@{}:{}{}", self.user, self.host, self.port, self.path)
    }
}

impl RemoteKind for FtpRemote {
    fn identity(&self) -> String {
        FtpRemote::identity(self)
    }
    fn label(&self) -> String {
        FtpRemote::identity(self)
    }
    fn kind(&self) -> &'static str {
        "FTP"
    }
    fn fs_type(&self) -> &'static str {
        "ftp"
    }
    fn has_secret(&self) -> bool {
        true
    }
    fn needs_secret(&self) -> bool {
        !self.is_anonymous()
    }
    fn to_remote(&self) -> Remote {
        Remote::Ftp(self.clone())
    }
    fn sync_state(&self) -> SyncState {
        SyncState::Ftp(self.clone())
    }
}
