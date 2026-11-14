//! S3 Remotes (ADR-0006): a bucket, or a prefix in one, listed over the S3 API.

use super::{Remote, RemoteKind};
use crate::index::SyncState;
use serde::{Deserialize, Serialize};

/// An S3 Remote: a bucket, or a prefix in one, listed over the S3 API. It holds no secret: typed
/// keys keep their secret in the OS keyring, under the Remote's identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
// No `skip_serializing_if` on the Options: bincode (the saved Index) cannot read back a skipped field.
pub struct S3Remote {
    pub bucket: String,
    /// Folder-like prefix without leading or trailing `/`; empty for the whole bucket.
    #[serde(default)]
    pub prefix: String,
    /// `https://host[:port]` of a custom endpoint (R2, MinIO, B2, Wasabi); `None` is AWS.
    #[serde(default)]
    pub endpoint: Option<String>,
    pub region: String,
    /// `endpoint/bucket/key` rather than `bucket.endpoint/key`.
    #[serde(default)]
    pub path_style: bool,
    /// A named profile of `~/.aws`; `None` is the standard chain (environment, then `default`).
    #[serde(default)]
    pub profile: Option<String>,
    /// Access key ID of keys typed into the dialog; its secret is in the keyring.
    #[serde(default)]
    pub access_key: Option<String>,
}

impl S3Remote {
    /// A Remote from what the user typed. `endpoint` may omit the scheme (https is assumed).
    pub fn new(
        bucket: &str,
        prefix: &str,
        endpoint: &str,
        region: &str,
        path_style: bool,
        profile: &str,
        access_key: &str,
    ) -> Result<S3Remote, String> {
        let bucket = bucket.trim();
        if bucket.is_empty() || bucket.contains(|c: char| c == '/' || c.is_whitespace()) {
            return Err("Bucket must be a bucket name, without slashes".into());
        }
        let region = region.trim();
        if region.is_empty() || region.contains(|c: char| c == '/' || c.is_whitespace()) {
            return Err("Region is required, such as us-east-1 (auto for Cloudflare R2)".into());
        }
        let endpoint = endpoint.trim().trim_end_matches('/');
        let endpoint = match endpoint {
            "" => None,
            e if e.contains(char::is_whitespace) => return Err("Endpoint must be a URL or host name".into()),
            e if e.starts_with("http://") || e.starts_with("https://") => Some(e.to_owned()),
            e if e.contains("://") => return Err("Endpoint must be http:// or https://".into()),
            e => Some(format!("https://{e}")),
        };
        let some = |text: &str| Some(text.trim().to_owned()).filter(|t| !t.is_empty());
        Ok(S3Remote {
            bucket: bucket.into(),
            prefix: prefix.trim().trim_matches('/').into(),
            endpoint,
            region: region.into(),
            path_style,
            profile: some(profile),
            access_key: some(access_key),
        })
    }

    /// `host[:port]` of the endpoint, or the AWS host of the region.
    pub fn endpoint_host(&self) -> String {
        match &self.endpoint {
            Some(e) => e
                .split_once("://")
                .map_or(e.as_str(), |(_, rest)| rest)
                .trim_end_matches('/')
                .to_owned(),
            None => format!("s3.{}.amazonaws.com", self.region),
        }
    }

    /// Whether requests go to `endpoint/bucket/key`: when chosen, and always for an endpoint
    /// named by an IP address or `localhost`, which cannot carry the bucket as a subdomain.
    pub fn uses_path_style(&self) -> bool {
        let host = self.endpoint_host();
        let name = match host.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or(v6),
            None => host
                .rsplit_once(':')
                .filter(|(_, port)| port.parse::<u16>().is_ok())
                .map_or(host.as_str(), |(name, _)| name),
        };
        self.path_style || name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::IpAddr>().is_ok()
    }

    /// `s3:<endpoint-host>/<bucket>/<prefix>`: the same Location wherever it is listed.
    pub fn identity(&self) -> String {
        format!("s3:{}/{}/{}", self.endpoint_host(), self.bucket, self.prefix)
    }

    /// `s3://bucket/prefix`, with the host of a custom endpoint, for display.
    pub fn label(&self) -> String {
        let name = format!("s3://{}/{}", self.bucket, self.prefix);
        match &self.endpoint {
            Some(_) => format!("{name} ({})", self.endpoint_host()),
            None => name,
        }
    }
}

impl RemoteKind for S3Remote {
    fn identity(&self) -> String {
        S3Remote::identity(self)
    }
    fn label(&self) -> String {
        S3Remote::label(self)
    }
    fn kind(&self) -> &'static str {
        "S3"
    }
    fn fs_type(&self) -> &'static str {
        "s3"
    }
    fn has_secret(&self) -> bool {
        self.access_key.is_some()
    }
    fn needs_secret(&self) -> bool {
        self.access_key.is_some()
    }
    fn to_remote(&self) -> Remote {
        Remote::S3(self.clone())
    }
    fn sync_state(&self) -> SyncState {
        SyncState::S3(self.clone())
    }
}
