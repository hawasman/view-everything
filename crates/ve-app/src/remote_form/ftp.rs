//! The FTP tab of the Remote dialog.

use super::{Field, RemoteForm, secret_hint, set, value};
use crate::settings_page::SettingsPage;
use crate::theme::palette;
use gpui_kit::component::input::InputState;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use ve_core::Remote;
use ve_ui_model::remote_form::{FtpFields, Shown};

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
        FtpFields::TITLE
    }

    fn note(&self) -> &'static str {
        FtpFields::NOTE
    }

    fn inputs(&self) -> Vec<&Entity<InputState>> {
        vec![&self.host, &self.port, &self.user, &self.password, &self.path]
    }

    fn reset(&self, window: &mut Window, cx: &mut App) {
        self.plain.set(false);
        secret_hint(&self.password, false, window, cx);
    }

    fn fill(&self, remote: &Remote, window: &mut Window, cx: &mut App) -> bool {
        let Some(Shown { fields: f, secret_kept }) = FtpFields::show(remote) else {
            return false;
        };
        self.plain.set(f.plain);
        set(&self.host, &f.host, window, cx);
        set(&self.port, &f.port, window, cx);
        set(&self.user, &f.user, window, cx);
        set(&self.password, "", window, cx);
        set(&self.path, &f.path, window, cx);
        secret_hint(&self.password, secret_kept, window, cx);
        true
    }

    fn read(&self, editing: Option<&Remote>, cx: &App) -> Result<(Remote, Option<String>), String> {
        FtpFields {
            host: value(&self.host, cx),
            port: value(&self.port, cx),
            user: value(&self.user, cx),
            password: value(&self.password, cx),
            path: value(&self.path, cx),
            plain: self.plain.get(),
        }
        .read(editing)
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
