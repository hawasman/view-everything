//! The Remote dialog's fields, one form per Remote kind, in the order of its tabs: the one place
//! in this window that names them all. What a Remote shows in them and reads back is
//! `ve_ui_model::remote_form`'s; this lays the fields out and keeps their text.

use rune::{El, TextEdit, Tx, col, row, text};
use ve_core::Remote;
use ve_ui_model::remote_form::{AzureFields, FtpFields, Read, S3Fields, Shown, SshFields, WebdavFields, secret_hint};

use crate::controls::{field, labelled, switch_row};
use crate::state::State;
use crate::theme::{self, Palette};

/// The tabs' titles, in order.
pub const TITLES: [&str; 5] = [
    SshFields::TITLE,
    S3Fields::TITLE,
    FtpFields::TITLE,
    WebdavFields::TITLE,
    AzureFields::TITLE,
];

/// The width of a field that holds a short number (FTP's port).
const PORT_W: f32 = 96.0;

/// The fields of every tab. A secret field's placeholder says whether a secret is kept already.
#[derive(Default)]
pub struct RemoteForms {
    pub ssh: Ssh,
    pub s3: S3,
    pub ftp: Ftp,
    pub webdav: Webdav,
    pub azure: Azure,
    /// Editing a Remote whose secret is stored: an empty secret field keeps it.
    secret_kept: bool,
}

#[derive(Default)]
pub struct Ssh {
    pub host: TextEdit,
    pub path: TextEdit,
}

#[derive(Default)]
pub struct S3 {
    pub bucket: TextEdit,
    pub prefix: TextEdit,
    pub endpoint: TextEdit,
    pub region: TextEdit,
    pub profile: TextEdit,
    pub key: TextEdit,
    pub secret: TextEdit,
    pub path_style: bool,
}

#[derive(Default)]
pub struct Ftp {
    pub host: TextEdit,
    pub port: TextEdit,
    pub user: TextEdit,
    pub password: TextEdit,
    pub path: TextEdit,
    pub plain: bool,
}

#[derive(Default)]
pub struct Webdav {
    pub url: TextEdit,
    pub user: TextEdit,
    pub password: TextEdit,
}

#[derive(Default)]
pub struct Azure {
    pub account: TextEdit,
    pub container: TextEdit,
    pub prefix: TextEdit,
    pub endpoint: TextEdit,
    pub secret: TextEdit,
    pub sas: bool,
}

fn t(e: &TextEdit) -> String {
    e.text.clone()
}

impl RemoteForms {
    /// Empties every tab, as for a new Remote.
    pub fn clear(&mut self) {
        *self = RemoteForms::default();
    }

    /// Shows `remote` in the tab of its kind (secrets are never shown), and returns that tab.
    pub fn fill(&mut self, remote: &Remote) -> Option<usize> {
        self.clear();
        let set = |e: &mut TextEdit, v: &str| e.replace_text(v.to_owned());
        if let Some(Shown { fields: f, secret_kept }) = SshFields::show(remote) {
            set(&mut self.ssh.host, &f.host);
            set(&mut self.ssh.path, &f.path);
            self.secret_kept = secret_kept;
            return Some(0);
        }
        if let Some(Shown { fields: f, secret_kept }) = S3Fields::show(remote) {
            let s = &mut self.s3;
            set(&mut s.bucket, &f.bucket);
            set(&mut s.prefix, &f.prefix);
            set(&mut s.endpoint, &f.endpoint);
            set(&mut s.region, &f.region);
            set(&mut s.profile, &f.profile);
            set(&mut s.key, &f.key);
            s.path_style = f.path_style;
            self.secret_kept = secret_kept;
            return Some(1);
        }
        if let Some(Shown { fields: f, secret_kept }) = FtpFields::show(remote) {
            let s = &mut self.ftp;
            set(&mut s.host, &f.host);
            set(&mut s.port, &f.port);
            set(&mut s.user, &f.user);
            set(&mut s.path, &f.path);
            s.plain = f.plain;
            self.secret_kept = secret_kept;
            return Some(2);
        }
        if let Some(Shown { fields: f, secret_kept }) = WebdavFields::show(remote) {
            set(&mut self.webdav.url, &f.url);
            set(&mut self.webdav.user, &f.user);
            self.secret_kept = secret_kept;
            return Some(3);
        }
        if let Some(Shown { fields: f, secret_kept }) = AzureFields::show(remote) {
            let s = &mut self.azure;
            set(&mut s.account, &f.account);
            set(&mut s.container, &f.container);
            set(&mut s.prefix, &f.prefix);
            set(&mut s.endpoint, &f.endpoint);
            s.sas = f.sas;
            self.secret_kept = secret_kept;
            return Some(4);
        }
        None
    }

    /// The Remote typed in on tab `tab`, with the secret typed for it (none typed: `None`).
    /// `editing` is the Remote the dialog edits: where the kind allows, its secret stays.
    pub fn read(&self, tab: usize, editing: Option<&Remote>) -> Read {
        match tab {
            0 => SshFields {
                host: t(&self.ssh.host),
                path: t(&self.ssh.path),
            }
            .read(),
            1 => {
                let s = &self.s3;
                S3Fields {
                    bucket: t(&s.bucket),
                    prefix: t(&s.prefix),
                    endpoint: t(&s.endpoint),
                    region: t(&s.region),
                    profile: t(&s.profile),
                    key: t(&s.key),
                    secret: t(&s.secret),
                    path_style: s.path_style,
                }
                .read(editing)
            }
            2 => {
                let s = &self.ftp;
                FtpFields {
                    host: t(&s.host),
                    port: t(&s.port),
                    user: t(&s.user),
                    password: t(&s.password),
                    path: t(&s.path),
                    plain: s.plain,
                }
                .read(editing)
            }
            3 => WebdavFields {
                url: t(&self.webdav.url),
                user: t(&self.webdav.user),
                password: t(&self.webdav.password),
            }
            .read(editing),
            _ => {
                let s = &self.azure;
                AzureFields {
                    account: t(&s.account),
                    container: t(&s.container),
                    prefix: t(&s.prefix),
                    endpoint: t(&s.endpoint),
                    secret: t(&s.secret),
                    sas: s.sas,
                }
                .read(editing)
            }
        }
    }

    /// The footer note of tab `tab`.
    pub fn note(tab: usize) -> &'static str {
        match tab {
            0 => SshFields::NOTE,
            1 => S3Fields::NOTE,
            2 => FtpFields::NOTE,
            3 => WebdavFields::NOTE,
            _ => AzureFields::NOTE,
        }
    }

    /// The fields of tab `tab`, laid out.
    pub fn body(&self, tab: usize, p: &Palette) -> El {
        let hint = secret_hint(self.secret_kept);
        match tab {
            0 => {
                let f = &self.ssh;
                col().w_full().gap(theme::GAP).child(pair(
                    labelled(
                        "Host",
                        input("remote/ssh/host", "Host", &f.host, "user@host or ssh config alias", false, p, |s| {
                            &mut forms(s).ssh.host
                        }),
                        p,
                    ),
                    labelled(
                        "Path",
                        input("remote/ssh/path", "Path", &f.path, "/srv/backup", false, p, |s| {
                            &mut forms(s).ssh.path
                        }),
                        p,
                    ),
                ))
            }
            1 => {
                let f = &self.s3;
                col()
                    .w_full()
                    .gap(theme::GAP)
                    .child(pair(
                        labelled(
                            "Bucket",
                            input("remote/s3/bucket", "Bucket", &f.bucket, "my-bucket", false, p, |s| {
                                &mut forms(s).s3.bucket
                            }),
                            p,
                        ),
                        labelled(
                            "Prefix",
                            input("remote/s3/prefix", "Prefix", &f.prefix, "backups/2024 (optional)", false, p, |s| {
                                &mut forms(s).s3.prefix
                            }),
                            p,
                        ),
                    ))
                    .child(pair(
                        labelled(
                            "Endpoint",
                            input(
                                "remote/s3/endpoint",
                                "Endpoint",
                                &f.endpoint,
                                "https://host:9000 (optional)",
                                false,
                                p,
                                |s| &mut forms(s).s3.endpoint,
                            ),
                            p,
                        ),
                        labelled(
                            "Region",
                            input("remote/s3/region", "Region", &f.region, "us-east-1", false, p, |s| {
                                &mut forms(s).s3.region
                            }),
                            p,
                        ),
                    ))
                    .child(labelled(
                        "Profile",
                        input("remote/s3/profile", "Profile", &f.profile, "default", false, p, |s| {
                            &mut forms(s).s3.profile
                        }),
                        p,
                    ))
                    .child(pair(
                        labelled(
                            "Access key",
                            input("remote/s3/key", "Access key", &f.key, "AKIA...", false, p, |s| &mut forms(s).s3.key),
                            p,
                        ),
                        labelled(
                            "Secret",
                            input("remote/s3/secret", "Secret", &f.secret, hint, true, p, |s| &mut forms(s).s3.secret),
                            p,
                        ),
                    ))
                    .child(switch_row(
                        "remote/s3/path-style",
                        "Path-style URLs (MinIO and most custom endpoints)",
                        f.path_style,
                        false,
                        p,
                        |s: &mut State, on, _: &mut Tx| {
                            forms(s).s3.path_style = on;
                            s.settings.remote.forget_check();
                        },
                    ))
            }
            2 => {
                let f = &self.ftp;
                let mut c = col()
                    .w_full()
                    .gap(theme::GAP)
                    .child(
                        row()
                            .w_full()
                            .gap(theme::GAP)
                            .child(labelled(
                                "Host",
                                input("remote/ftp/host", "Host", &f.host, "ftp.example.com", false, p, |s| {
                                    &mut forms(s).ftp.host
                                }),
                                p,
                            ))
                            .child(
                                labelled(
                                    "Port",
                                    input("remote/ftp/port", "Port", &f.port, "21", false, p, |s| &mut forms(s).ftp.port),
                                    p,
                                )
                                .grow(0.0)
                                .w(PORT_W)
                                .min_w(PORT_W),
                            ),
                    )
                    .child(pair(
                        labelled(
                            "User",
                            input("remote/ftp/user", "User", &f.user, "anonymous", false, p, |s| {
                                &mut forms(s).ftp.user
                            }),
                            p,
                        ),
                        labelled(
                            "Password",
                            input("remote/ftp/password", "Password", &f.password, hint, true, p, |s| {
                                &mut forms(s).ftp.password
                            }),
                            p,
                        ),
                    ))
                    .child(labelled(
                        "Path",
                        input("remote/ftp/path", "Path", &f.path, "/pub (optional)", false, p, |s| {
                            &mut forms(s).ftp.path
                        }),
                        p,
                    ))
                    .child(switch_row(
                        "remote/ftp/plain",
                        "Allow plain FTP (no encryption)",
                        f.plain,
                        false,
                        p,
                        |s: &mut State, on, _: &mut Tx| {
                            forms(s).ftp.plain = on;
                            s.settings.remote.forget_check();
                        },
                    ));
                if f.plain {
                    c = c.child(
                        text("The password and every file name cross the network in clear text. Use only on a network you trust.")
                            .key("remote/ftp/plain-warning")
                            .w_full()
                            .wrap()
                            .font(theme::SMALL)
                            .color(p.warning),
                    );
                }
                c
            }
            3 => {
                let f = &self.webdav;
                col()
                    .w_full()
                    .gap(theme::GAP)
                    .child(labelled(
                        "URL",
                        input(
                            "remote/webdav/url",
                            "URL",
                            &f.url,
                            "https://host/remote.php/dav/files/me",
                            false,
                            p,
                            |s| &mut forms(s).webdav.url,
                        ),
                        p,
                    ))
                    .child(pair(
                        labelled(
                            "User",
                            input("remote/webdav/user", "User", &f.user, "empty for none", false, p, |s| {
                                &mut forms(s).webdav.user
                            }),
                            p,
                        ),
                        labelled(
                            "Password",
                            input("remote/webdav/password", "Password", &f.password, hint, true, p, |s| {
                                &mut forms(s).webdav.password
                            }),
                            p,
                        ),
                    ))
            }
            _ => {
                let f = &self.azure;
                let secret = if f.sas { "SAS token" } else { "Account key" };
                col()
                    .w_full()
                    .gap(theme::GAP)
                    .child(pair(
                        labelled(
                            "Account",
                            input("remote/azure/account", "Account", &f.account, "mystorageaccount", false, p, |s| {
                                &mut forms(s).azure.account
                            }),
                            p,
                        ),
                        labelled(
                            "Container",
                            input("remote/azure/container", "Container", &f.container, "backups", false, p, |s| {
                                &mut forms(s).azure.container
                            }),
                            p,
                        ),
                    ))
                    .child(pair(
                        labelled(
                            "Prefix",
                            input("remote/azure/prefix", "Prefix", &f.prefix, "2024 (optional)", false, p, |s| {
                                &mut forms(s).azure.prefix
                            }),
                            p,
                        ),
                        labelled(
                            "Endpoint",
                            input(
                                "remote/azure/endpoint",
                                "Endpoint",
                                &f.endpoint,
                                "Azurite etc. (optional)",
                                false,
                                p,
                                |s| &mut forms(s).azure.endpoint,
                            ),
                            p,
                        ),
                    ))
                    .child(labelled(
                        secret,
                        input("remote/azure/secret", secret, &f.secret, hint, true, p, |s| {
                            &mut forms(s).azure.secret
                        }),
                        p,
                    ))
                    .child(switch_row(
                        "remote/azure/sas",
                        "The secret is a SAS token, not an account key",
                        f.sas,
                        false,
                        p,
                        |s: &mut State, on, _: &mut Tx| {
                            forms(s).azure.sas = on;
                            s.settings.remote.forget_check();
                        },
                    ))
            }
        }
    }
}

/// The dialog's forms in the window's state.
fn forms(s: &mut State) -> &mut RemoteForms {
    &mut s.settings.remote.forms
}

/// Two fields side by side.
fn pair(a: El, b: El) -> El {
    row().w_full().gap(theme::GAP).child(a).child(b)
}

/// A field of the dialog: typing in it forgets what the last Test found, which was for the
/// details as they were.
fn input(
    key: &str,
    label: &str,
    value: &TextEdit,
    placeholder: &str,
    secret: bool,
    p: &Palette,
    edit: impl for<'a> Fn(&'a mut State) -> &'a mut TextEdit + 'static,
) -> El {
    field(key, label, value, placeholder, secret, p, edit).on_input_change(|s: &mut State, _: &mut Tx| s.settings.remote.forget_check())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filled_remote_reads_back_as_itself() {
        let remote = Remote::new("me@nas", "/srv/backup").unwrap();
        let mut forms = RemoteForms::default();
        assert_eq!(forms.fill(&remote), Some(0));
        let (read, secret) = forms.read(0, Some(&remote)).unwrap();
        assert_eq!((read, secret), (remote, None));
    }

    #[test]
    fn filling_another_kind_empties_the_tab_typed_in_before() {
        let mut forms = RemoteForms::default();
        forms.ssh.host.replace_text("typed@host".to_owned());
        let webdav = Remote::Webdav(ve_core::WebdavRemote::new("https://dav.example/files", "").unwrap());
        assert_eq!(forms.fill(&webdav), Some(3));
        assert_eq!(forms.ssh.host.text, "");
        assert_eq!(forms.webdav.url.text, "https://dav.example/files");
    }
}
