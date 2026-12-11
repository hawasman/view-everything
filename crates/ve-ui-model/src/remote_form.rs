//! The Remote dialog's fields as text, one model per Remote kind: what a Remote shows in them, and
//! the Remote (with the secret typed for it) they read back. A window lays the fields out and
//! copies its text boxes in and out of these.

use ve_core::{AzureRemote, FtpRemote, FtpTls, Remote, S3Remote, WebdavRemote};

/// The placeholder of a secret field: kept already (when editing a Remote that has one), or to be kept.
pub fn secret_hint(kept: bool) -> &'static str {
    if kept {
        "unchanged (in the OS keyring)"
    } else {
        "stored in the OS keyring"
    }
}

/// What a Remote's fields read back: the Remote, and the secret typed for it (none typed: `None`).
pub type Read = Result<(Remote, Option<String>), String>;

/// A Remote shown in its kind's fields. Secrets are never shown: `secret_kept` says whether one is
/// stored for it, for the secret field's placeholder.
pub struct Shown<F> {
    pub fields: F,
    pub secret_kept: bool,
}

/// The SSH tab: `host` and `path`, as typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshFields {
    pub host: String,
    pub path: String,
}

impl SshFields {
    pub const TITLE: &str = "SSH";
    pub const NOTE: &str = "Keys and ssh-agent only";

    pub fn show(remote: &Remote) -> Option<Shown<Self>> {
        let Remote::Ssh(remote) = remote else { return None };
        Some(Shown {
            fields: SshFields {
                host: remote.host.clone(),
                path: remote.path.clone(),
            },
            secret_kept: false,
        })
    }

    pub fn read(&self) -> Read {
        Ok((Remote::new(&self.host, &self.path)?, None))
    }
}

/// The S3 tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct S3Fields {
    pub bucket: String,
    pub prefix: String,
    pub endpoint: String,
    pub region: String,
    pub profile: String,
    pub key: String,
    pub secret: String,
    /// `endpoint/bucket/key` URLs.
    pub path_style: bool,
}

impl S3Fields {
    pub const TITLE: &str = "S3";
    pub const NOTE: &str = "Keys left empty: AWS_* or ~/.aws";

    pub fn show(remote: &Remote) -> Option<Shown<Self>> {
        let Remote::S3(remote) = remote else { return None };
        Some(Shown {
            fields: S3Fields {
                bucket: remote.bucket.clone(),
                prefix: remote.prefix.clone(),
                endpoint: remote.endpoint.clone().unwrap_or_default(),
                region: remote.region.clone(),
                profile: remote.profile.clone().unwrap_or_default(),
                key: remote.access_key.clone().unwrap_or_default(),
                secret: String::new(),
                path_style: remote.path_style,
            },
            secret_kept: remote.access_key.is_some(),
        })
    }

    /// Empty Region and Endpoint are taken from the profile or the environment, as the AWS tools
    /// do. The secret of the Remote being edited (`editing`) stays when none is typed for the
    /// same Access key.
    pub fn read(&self, editing: Option<&Remote>) -> Read {
        let (profile, key, secret) = (self.profile.trim(), self.key.trim(), self.secret.as_str());
        let defaults = ve_scan::s3::with_system_chain(|c| c.defaults(Some(profile).filter(|p| !p.is_empty())));
        let (mut region, mut endpoint) = (self.region.trim().to_owned(), self.endpoint.trim().to_owned());
        if region.is_empty() {
            region = defaults.region.unwrap_or_else(|| "us-east-1".into());
        }
        if endpoint.is_empty() {
            endpoint = defaults.endpoint.unwrap_or_default();
        }
        let remote = S3Remote::new(
            self.bucket.trim(),
            self.prefix.trim(),
            &endpoint,
            &region,
            self.path_style,
            profile,
            key,
        )?;
        let kept = matches!(editing, Some(Remote::S3(old)) if old.access_key.is_some() && old.access_key == remote.access_key);
        match (key.is_empty(), secret.is_empty()) {
            (false, _) if !profile.is_empty() => return Err("Use a Profile or an Access key, not both".into()),
            (false, true) if kept => {}
            (false, true) => return Err("Enter the Secret key that goes with the Access key".into()),
            (true, false) => return Err("Enter the Access key that goes with the Secret key".into()),
            _ => {}
        }
        Ok((Remote::S3(remote), Some(secret.to_owned()).filter(|s| !s.is_empty())))
    }
}

/// The FTP tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FtpFields {
    pub host: String,
    pub port: String,
    pub user: String,
    pub password: String,
    pub path: String,
    /// FTP without TLS.
    pub plain: bool,
}

impl FtpFields {
    pub const TITLE: &str = "FTP";
    pub const NOTE: &str = "Passive mode, FTPS (AUTH TLS) by default";

    pub fn show(remote: &Remote) -> Option<Shown<Self>> {
        let Remote::Ftp(remote) = remote else { return None };
        Some(Shown {
            fields: FtpFields {
                host: remote.host.clone(),
                port: remote.port.to_string(),
                user: remote.user.clone(),
                password: String::new(),
                path: remote.path.clone(),
                plain: remote.tls == FtpTls::Plain,
            },
            secret_kept: !remote.is_anonymous(),
        })
    }

    /// The password of the Remote being edited stays when none is typed.
    pub fn read(&self, editing: Option<&Remote>) -> Read {
        let port = match self.port.trim() {
            "" => 21,
            p => p.parse().map_err(|_| "Port must be a number, usually 21".to_owned())?,
        };
        let tls = if self.plain { FtpTls::Plain } else { FtpTls::Explicit };
        let remote = FtpRemote::new(self.host.trim(), port, self.user.trim(), self.path.trim(), tls)?;
        let kept = matches!(editing, Some(Remote::Ftp(old)) if !old.is_anonymous());
        if self.password.is_empty() && !remote.is_anonymous() && !kept {
            return Err("Enter the password for this user".into());
        }
        Ok((Remote::Ftp(remote), Some(self.password.clone()).filter(|p| !p.is_empty())))
    }
}

/// The WebDAV tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebdavFields {
    pub url: String,
    pub user: String,
    pub password: String,
}

impl WebdavFields {
    pub const TITLE: &str = "WebDAV";
    pub const NOTE: &str = "Basic auth: prefer https";

    pub fn show(remote: &Remote) -> Option<Shown<Self>> {
        let Remote::Webdav(remote) = remote else { return None };
        Some(Shown {
            fields: WebdavFields {
                url: remote.url.clone(),
                user: remote.user.clone(),
                password: String::new(),
            },
            secret_kept: !remote.user.is_empty(),
        })
    }

    /// The password of the Remote being edited stays when none is typed and the server and user
    /// are unchanged.
    pub fn read(&self, editing: Option<&Remote>) -> Read {
        let remote = WebdavRemote::new(self.url.trim(), self.user.trim())?;
        // The stored password is only for the server and user it was typed for.
        let kept = matches!(editing, Some(Remote::Webdav(old)) if !old.user.is_empty() && *old == remote);
        if self.password.is_empty() && !remote.user.is_empty() && !kept {
            return Err("Enter the password for this user".into());
        }
        let password = Some(self.password.clone()).filter(|p| !p.is_empty() && !remote.user.is_empty());
        Ok((Remote::Webdav(remote), password))
    }
}

/// The Azure tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AzureFields {
    pub account: String,
    pub container: String,
    pub prefix: String,
    pub endpoint: String,
    pub secret: String,
    /// The secret is a SAS token rather than an account key.
    pub sas: bool,
}

impl AzureFields {
    pub const TITLE: &str = "Azure";
    pub const NOTE: &str = "Account key or SAS token";

    pub fn show(remote: &Remote) -> Option<Shown<Self>> {
        let Remote::Azure(remote) = remote else { return None };
        Some(Shown {
            fields: AzureFields {
                account: remote.account.clone(),
                container: remote.container.clone(),
                prefix: remote.prefix.clone(),
                endpoint: remote.endpoint.clone().unwrap_or_default(),
                secret: String::new(),
                sas: remote.sas,
            },
            secret_kept: true,
        })
    }

    /// The secret of the Remote being edited stays when none is typed, unless it was the other
    /// kind of secret or is for another endpoint.
    pub fn read(&self, editing: Option<&Remote>) -> Read {
        let remote = AzureRemote::new(
            self.account.trim(),
            self.container.trim(),
            self.prefix.trim(),
            self.endpoint.trim(),
            self.sas,
        )?;
        let secret = self.secret.trim();
        // The stored secret is only for the endpoint and kind it was typed for.
        let kept = matches!(editing, Some(Remote::Azure(old)) if old.identity() == remote.identity() && old.sas == self.sas);
        if secret.is_empty() && !kept {
            return Err(if self.sas { "Enter the SAS token" } else { "Enter the account key" }.into());
        }
        Ok((Remote::Azure(remote), Some(secret.to_owned()).filter(|s| !s.is_empty())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shown_remote_reads_back_as_itself_keeping_its_secret() {
        let ftp = FtpFields {
            host: " ftp.example.org ".into(),
            port: "2121".into(),
            user: "me".into(),
            password: "pw".into(),
            path: "/pub".into(),
            plain: false,
        };
        let (remote, secret) = ftp.read(None).unwrap();
        assert_eq!(secret.as_deref(), Some("pw"));
        let shown = FtpFields::show(&remote).unwrap();
        assert!(shown.secret_kept);
        assert!(shown.fields.password.is_empty(), "a secret is never shown");
        // Editing it with no password typed keeps the stored one.
        assert_eq!(shown.fields.read(Some(&remote)).unwrap(), (remote.clone(), None));
        // A new Remote needs one.
        assert!(shown.fields.read(None).is_err());
        assert!(SshFields::show(&remote).is_none());
    }

    #[test]
    fn a_webdav_password_is_kept_only_for_the_same_server_and_user() {
        let typed = WebdavFields {
            url: "https://dav.example.org/files".into(),
            user: "me".into(),
            password: "pw".into(),
        };
        let (remote, _) = typed.read(None).unwrap();
        let mut other_user = WebdavFields::show(&remote).unwrap().fields;
        assert!(other_user.read(Some(&remote)).is_ok());
        other_user.user = "you".into();
        assert!(other_user.read(Some(&remote)).is_err());
    }

    #[test]
    fn an_azure_secret_of_the_other_kind_is_not_kept() {
        let typed = AzureFields {
            account: "acct".into(),
            container: "box".into(),
            secret: " key ".into(),
            ..AzureFields::default()
        };
        let (remote, secret) = typed.read(None).unwrap();
        assert_eq!(secret.as_deref(), Some("key"));
        let mut shown = AzureFields::show(&remote).unwrap().fields;
        assert!(shown.read(Some(&remote)).is_ok());
        shown.sas = true;
        assert_eq!(shown.read(Some(&remote)).unwrap_err(), "Enter the SAS token");
    }

    #[test]
    fn an_s3_profile_and_access_key_together_are_refused() {
        let fields = S3Fields {
            bucket: "b".into(),
            region: "eu-west-1".into(),
            endpoint: "https://s3.example.org".into(),
            profile: "work".into(),
            key: "AKIA1".into(),
            secret: "s".into(),
            ..S3Fields::default()
        };
        assert_eq!(fields.read(None).unwrap_err(), "Use a Profile or an Access key, not both");
    }
}
