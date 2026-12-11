//! The WebDAV tab of the Remote dialog.

use super::{Field, RemoteForm, secret_hint, set, value};
use crate::settings_page::SettingsPage;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use ve_core::Remote;
use ve_ui_model::remote_form::{Shown, WebdavFields};

pub(super) struct WebdavForm {
    url: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
}

impl WebdavForm {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let mut input = |hint: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let (url, user) = (input("https://host/remote.php/dav/files/me"), input("empty for none"));
        let password = cx.new(|cx| InputState::new(window, cx).placeholder("stored in the OS keyring").masked(true));
        Self { url, user, password }
    }
}

impl RemoteForm for WebdavForm {
    fn title(&self) -> &'static str {
        WebdavFields::TITLE
    }

    fn note(&self) -> &'static str {
        WebdavFields::NOTE
    }

    fn inputs(&self) -> Vec<&Entity<InputState>> {
        vec![&self.url, &self.user, &self.password]
    }

    fn reset(&self, window: &mut Window, cx: &mut App) {
        secret_hint(&self.password, false, window, cx);
    }

    fn fill(&self, remote: &Remote, window: &mut Window, cx: &mut App) -> bool {
        let Some(Shown { fields: f, secret_kept }) = WebdavFields::show(remote) else {
            return false;
        };
        set(&self.url, &f.url, window, cx);
        set(&self.user, &f.user, window, cx);
        set(&self.password, "", window, cx);
        secret_hint(&self.password, secret_kept, window, cx);
        true
    }

    fn read(&self, editing: Option<&Remote>, cx: &App) -> Result<(Remote, Option<String>), String> {
        WebdavFields {
            url: value(&self.url, cx),
            user: value(&self.user, cx),
            password: value(&self.password, cx),
        }
        .read(editing)
    }

    fn body(&self, field: &Field<'_>, _page: &Entity<SettingsPage>, _cx: &App) -> Div {
        let credentials = h_flex()
            .gap(px(12.))
            .child(field("User", &self.user))
            .child(field("Password", &self.password));
        v_flex().gap(px(11.)).child(field("URL", &self.url)).child(credentials)
    }
}
