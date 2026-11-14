//! Remotes, one module per kind: its type, how it is checked when typed in, what makes it the
//! same Location wherever it is listed, and how it is shown. [`Remote`] and [`SyncState`] list
//! the kinds; `Remote::kind_impl` and [`SyncState::remote`] are the only `match`es over them
//! here. What a kind does over the network is in ve-scan's module of the same name, its fields
//! in the Remote dialog in ve-app's `remote_form`.
//!
//! A new kind is a module here implementing `RemoteKind`, a variant of [`Remote`] and one at the
//! end of [`SyncState`], a module in ve-scan implementing its `Protocol`, and a form in ve-app;
//! each crate's list of kinds (the `match`es here, `ve_scan::remote::protocol` and
//! `volume_protocol`, `RemoteForms::new`) gains a line.

mod azure;
mod ftp;
mod s3;
mod ssh;
mod webdav;

pub use azure::AzureRemote;
pub use ftp::{FtpRemote, FtpTls};
pub use s3::S3Remote;
pub use ssh::SshRemote;
pub use webdav::WebdavRemote;

use crate::index::SyncState;
use serde::{Deserialize, Serialize};

/// A Remote Location: storage reached over a network protocol, read-only.
///
/// The settings file stores it untagged: serde tries the kinds in this order, so a new kind
/// whose fields another kind's could match goes before that kind.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Remote {
    // First: an SSH Remote's `host` and `path` alone would also match this one's fields.
    Ftp(FtpRemote),
    Ssh(SshRemote),
    S3(S3Remote),
    // Last: their fields (`url`, `account`) are their own, so no other kind matches them.
    Webdav(WebdavRemote),
    Azure(AzureRemote),
}

impl Remote {
    /// An SSH Remote from what the user typed; see [`SshRemote::new`].
    pub fn new(host: &str, path: &str) -> Result<Remote, String> {
        SshRemote::new(host, path).map(Remote::Ssh)
    }

    /// The kind's own behaviour, defined in the kind's module.
    fn kind_impl(&self) -> &dyn RemoteKind {
        match self {
            Remote::Ssh(r) => r,
            Remote::S3(r) => r,
            Remote::Ftp(r) => r,
            Remote::Webdav(r) => r,
            Remote::Azure(r) => r,
        }
    }

    /// What makes this Remote the same Location wherever it is listed: `ssh:user@host:/path`,
    /// `s3:host/bucket/prefix` or `ftp://user@host:port/path`.
    pub fn identity(&self) -> String {
        self.kind_impl().identity()
    }

    /// `user@host:/path` or `s3://bucket/prefix`, for display.
    pub fn label(&self) -> String {
        self.kind_impl().label()
    }

    /// What to show for this Remote: the user's `name` when it has one (trimmed, not empty), else
    /// its [`label`](Remote::label). The name is kept in the settings, not in the Remote, so it
    /// never changes the Remote's identity or the saved Index.
    pub fn display_name(&self, name: Option<&str>) -> String {
        match name.map(str::trim).filter(|n| !n.is_empty()) {
            Some(name) => name.to_owned(),
            None => self.label(),
        }
    }

    /// The protocol, for the Remote · tag.
    pub fn kind(&self) -> &'static str {
        self.kind_impl().kind()
    }

    /// Whether it may keep a secret in the OS keyring, under its identity.
    pub fn has_secret(&self) -> bool {
        self.kind_impl().has_secret()
    }

    /// Whether it cannot connect without a secret.
    pub fn needs_secret(&self) -> bool {
        self.kind_impl().needs_secret()
    }

    /// The Volume's filesystem type and SyncState for this Remote.
    pub(crate) fn sync_state(&self) -> (&'static str, SyncState) {
        let kind = self.kind_impl();
        (kind.fs_type(), kind.sync_state())
    }
}

impl SyncState {
    /// The Remote this is the state of, if it is one.
    pub fn remote(&self) -> Option<Remote> {
        let kind: &dyn RemoteKind = match self {
            SyncState::Ssh(r) => r,
            SyncState::S3(r) => r,
            SyncState::Ftp(r) => r,
            SyncState::Webdav(r) => r,
            SyncState::Azure(r) => r,
            SyncState::Walk | SyncState::Ntfs { .. } => return None,
        };
        Some(kind.to_remote())
    }
}

/// What one Remote kind defines in ve-core, in the kind's module.
trait RemoteKind {
    /// What makes the Remote the same Location wherever it is listed.
    fn identity(&self) -> String;
    /// Its address, for display.
    fn label(&self) -> String;
    /// The protocol, for the Remote · tag.
    fn kind(&self) -> &'static str;
    /// The filesystem type of its Volume.
    fn fs_type(&self) -> &'static str;
    /// Whether it may keep a secret in the OS keyring, under its identity.
    fn has_secret(&self) -> bool {
        false
    }
    /// Whether it cannot connect without a secret.
    fn needs_secret(&self) -> bool {
        false
    }
    fn to_remote(&self) -> Remote;
    /// The SyncState of its Volume. SyncState's variant order is the saved Index's wire format: a
    /// new kind's variant goes last.
    fn sync_state(&self) -> SyncState;
}
