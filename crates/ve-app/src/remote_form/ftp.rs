//! The FTP tab of the Remote dialog.

use super::{Field, RemoteForm, secret_hint, set};
use crate::settings_page::SettingsPage;
use crate::theme::palette;
use gpui_kit::component::input::InputState;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use ve_core::{FtpRemote, FtpTls, Remote};

pub(super) struct FtpForm {
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    path: Entity<InputState>,
    /// FTP without TLS was switched on.
    plain: Rc<Cell<bool>>,
}

impl FtpForm {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let mut input = |hint: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let (host, port, user, path) = (input("ftp.example.com"), input("21"), input("anonymous"), input("/pub (optional)"));
        let password = cx.new(|cx| InputState::new(window, cx).placeholder("stored in the OS keyring").masked(true));
        // Screenshots: VE_DIALOG_PLAIN opens the dialog with the plain toggle on.
        let plain = cfg!(feature = "bench") && std::env::var_os("VE_DIALOG_PLAIN").is_some();
        Self {
            host,
            port,
            user,
            password,
            path,
            plain: Rc::new(Cell::new(plain)),
        }
    }
}

impl RemoteForm for FtpForm {
    fn title(&self) -> &'static str {
        "FTP"
    }

    fn note(&self) -> &'static str {
        "Passive mode, FTPS (AUTH TLS) by default"
    }

    fn inputs(&self) -> Vec<&Entity<InputState>> {
        vec![&self.host, &self.port, &self.user, &self.password, &self.path]
    }

    fn reset(&self, window: &mut Window, cx: &mut App) {
        self.plain.set(false);
        secret_hint(&self.password, false, window, cx);
    }

    fn fill(&self, remote: &Remote, window: &mut Window, cx: &mut App) -> bool {
        let Remote::Ftp(remote) = remote else { return false };
        self.plain.set(remote.tls == FtpTls::Plain);
        set(&self.host, &remote.host, window, cx);
        set(&self.port, &remote.port.to_string(), window, cx);
        set(&self.user, &remote.user, window, cx);
        set(&self.password, "", window, cx);
        set(&self.path, &remote.path, window, cx);
        secret_hint(&self.password, !remote.is_anonymous(), window, cx);
        true
    }

    /// The password of the Remote being edited stays when none is typed.
    fn read(&self, editing: Option<&Remote>, cx: &App) -> Result<(Remote, Option<String>), String> {
        let text = |i: &Entity<InputState>| i.read(cx).value().trim().to_owned();
        let port = match text(&self.port).as_str() {
            "" => 21,
            p => p.parse().map_err(|_| "Port must be a number, usually 21".to_owned())?,
        };
        let tls = if self.plain.get() { FtpTls::Plain } else { FtpTls::Explicit };
        let remote = FtpRemote::new(&text(&self.host), port, &text(&self.user), &text(&self.path), tls)?;
        let password = self.password.read(cx).value().to_string();
        let kept = matches!(editing, Some(Remote::Ftp(old)) if !old.is_anonymous());
        if password.is_empty() && !remote.is_anonymous() && !kept {
            return Err("Enter the password for this user".into());
        }
        Ok((Remote::Ftp(remote), Some(password).filter(|p| !p.is_empty())))
    }

    fn body(&self, field: &Field<'_>, page: &Entity<SettingsPage>, cx: &App) -> Div {
        let (plain, p) = (self.plain.get(), palette(cx));
        v_flex()
            .gap(px(11.))
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(field("Host", &self.host))
                    .child(div().w(px(96.)).child(field("Port", &self.port))),
            )
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(field("User", &self.user))
                    .child(field("Password", &self.password)),
            )
            .child(field("Path", &self.path))
            .child(
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .child(Switch::new("ftp-allow-plain").checked(plain).on_click({
                        let (page, flag) = (page.clone(), self.plain.clone());
                        move |checked: &bool, _, cx| {
                            flag.set(*checked);
                            page.update(cx, |page, cx| page.forget_check(cx));
                        }
                    }))
                    .child(div().text_color(p.muted).child("Allow plain FTP (no encryption)")),
            )
            .when(plain, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(p.warning)
                        .child("The password and every file name cross the network in clear text. Use only on a network you trust."),
                )
            })
    }
}
