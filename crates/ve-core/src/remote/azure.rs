//! Azure Blob Remotes: a container, or a prefix in one, listed flat like S3.

use super::{Remote, RemoteKind};
use crate::index::SyncState;
use serde::{Deserialize, Serialize};

/// An Azure Blob Remote: a container, or a prefix in one, listed flat like S3. It holds no
/// secret: the account key or SAS token is in the OS keyring, under the Remote's identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AzureRemote {
    pub account: String,
    pub container: String,
    /// Folder-like prefix without leading or trailing `/`; empty for the whole container.
    #[serde(default)]
    pub prefix: String,
    /// `https://host[:port][/account]` of a custom endpoint (Azurite, sovereign clouds); `None` is
    /// `https://<account>.blob.core.windows.net`.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// The secret is a SAS token rather than an account key.
    #[serde(default)]
    pub sas: bool,
}

impl AzureRemote {
    /// A Remote from what the user typed. `endpoint` may omit the scheme (https is assumed).
    pub fn new(account: &str, container: &str, prefix: &str, endpoint: &str, sas: bool) -> Result<AzureRemote, String> {
        let (account, container) = (account.trim(), container.trim());
        if account.is_empty() || account.contains(|c: char| !c.is_ascii_alphanumeric()) {
            return Err("Account must be the storage account name, letters and digits only".into());
        }
        if container.is_empty() || container.contains(|c: char| c == '/' || c.is_whitespace()) {
            return Err("Container must be a container name, without slashes".into());
        }
        let endpoint = endpoint.trim().trim_end_matches('/');
        let endpoint = match endpoint {
            "" => None,
            e if e.contains(|c: char| c.is_whitespace() || "?#".contains(c)) => return Err("Endpoint must be a URL or host name".into()),
            e if e.starts_with("http://") || e.starts_with("https://") => Some(e.to_owned()),
            e if e.contains("://") => return Err("Endpoint must be http:// or https://".into()),
            e => Some(format!("https://{e}")),
        };
        Ok(AzureRemote {
            account: account.into(),
            container: container.into(),
            prefix: prefix.trim().trim_matches('/').into(),
            endpoint,
            sas,
        })
    }

    /// The service URL: the custom endpoint, or the account's Blob endpoint.
    pub fn base_url(&self) -> String {
        self.endpoint
            .clone()
            .unwrap_or_else(|| format!("https://{}.blob.core.windows.net", self.account))
    }

    /// `azure:<service host and path>/<container>/<prefix>`: the same Location wherever it is listed.
    pub fn identity(&self) -> String {
        let base = self.base_url();
        let base = base.split_once("://").map_or(base.as_str(), |(_, rest)| rest);
        format!("azure:{base}/{}/{}", self.container, self.prefix)
    }

    /// `azure://account/container/prefix`, with the host of a custom endpoint, for display.
    pub fn label(&self) -> String {
        let name = format!("azure://{}/{}/{}", self.account, self.container, self.prefix);
        match &self.endpoint {
            Some(e) => format!("{name} ({})", e.split_once("://").map_or(e.as_str(), |(_, rest)| rest)),
            None => name,
        }
    }
}

impl RemoteKind for AzureRemote {
    fn identity(&self) -> String {
        AzureRemote::identity(self)
    }
    fn label(&self) -> String {
        AzureRemote::label(self)
    }
    fn kind(&self) -> &'static str {
        "Azure Blob"
    }
    fn fs_type(&self) -> &'static str {
        "azure"
    }
    fn has_secret(&self) -> bool {
        true
    }
    fn needs_secret(&self) -> bool {
        true
    }
    fn to_remote(&self) -> Remote {
        Remote::Azure(self.clone())
    }
    fn sync_state(&self) -> SyncState {
        SyncState::Azure(self.clone())
    }
}
