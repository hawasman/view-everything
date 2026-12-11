//! WebDAV Remotes: a folder on a WebDAV server, walked one folder at a time.

use super::{Remote, RemoteKind};
use crate::index::SyncState;
use serde::{Deserialize, Serialize};

/// A WebDAV Remote: a folder on a WebDAV server, walked one folder at a time. It holds no
/// password: that is in the OS keyring, under the Remote's identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WebdavRemote {
    /// `https://host[:port]/path` of the folder, without a trailing `/`.
    pub url: String,
    /// Basic-auth user; empty for a server that needs none.
    #[serde(default)]
    pub user: String,
}

impl WebdavRemote {
    /// A Remote from what the user typed. The user is typed apart from the URL, never inside it.
    pub fn new(url: &str, user: &str) -> Result<WebdavRemote, String> {
        let (url, user) = (url.trim().trim_end_matches('/'), user.trim());
        let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
        let host = rest.map_or("", |r| r.split('/').next().unwrap_or(""));
        if host.is_empty() || url.contains(|c: char| c.is_whitespace() || "?#".contains(c)) {
            return Err("URL must be a folder such as https://host/dav (no query)".into());
        }
        if host.contains('@') {
            return Err("Type the user in User, not in the URL".into());
        }
        if user.contains(|c: char| c.is_whitespace() || c == ':') {
            return Err("User must not contain spaces or a colon".into());
        }
        Ok(WebdavRemote {
            url: url.into(),
            user: user.into(),
        })
    }

    /// `webdav:user@https://host/path`: the same Location wherever it is listed.
    pub fn identity(&self) -> String {
        match self.user.is_empty() {
            true => format!("webdav:{}", self.url),
            false => format!("webdav:{}@{}", self.user, self.url),
        }
    }
}

impl RemoteKind for WebdavRemote {
    fn identity(&self) -> String {
        WebdavRemote::identity(self)
    }
    fn label(&self) -> String {
        self.url.clone()
    }
    fn kind(&self) -> &'static str {
        "WebDAV"
    }
    fn fs_type(&self) -> &'static str {
        "webdav"
    }
    fn has_secret(&self) -> bool {
        !self.user.is_empty()
    }
    fn needs_secret(&self) -> bool {
        !self.user.is_empty()
    }
    fn to_remote(&self) -> Remote {
        Remote::Webdav(self.clone())
    }
    fn sync_state(&self) -> SyncState {
        SyncState::Webdav(self.clone())
    }
}
