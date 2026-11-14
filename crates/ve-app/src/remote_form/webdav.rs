//! The WebDAV tab of the Remote dialog.

use super::{Field, RemoteForm, secret_hint, set};
use crate::settings_page::SettingsPage;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use ve_core::{Remote, WebdavRemote};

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
        "WebDAV"
    }

    fn note(&self) -> &'static str {
        "Basic auth: prefer https"
    }

    fn inputs(&self) -> Vec<&Entity<InputState>> {
        vec![&self.url, &self.user, &self.password]
    }

    fn reset(&self, window: &mut Window, cx: &mut App) {
        secret_hint(&self.password, false, window, cx);
    }

    fn fill(&self, remote: &Remote, window: &mut Window, cx: &mut App) -> bool {
        let Remote::Webdav(remote) = remote else { return false };
        set(&self.url, &remote.url, window, cx);
        set(&self.user, &remote.user, window, cx);
        set(&self.password, "", window, cx);
        secret_hint(&self.password, !remote.user.is_empty(), window, cx);
        true
    }

    /// The password of the Remote being edited stays when none is typed and the server and user
    /// are unchanged.
    fn read(&self, editing: Option<&Remote>, cx: &App) -> Result<(Remote, Option<String>), String> {
        let text = |i: &Entity<InputState>| i.read(cx).value().trim().to_owned();
        let remote = WebdavRemote::new(&text(&self.url), &text(&self.user))?;
        let password = self.password.read(cx).value().to_string();
        // The stored password is only for the server and user it was typed for.
        let kept = matches!(editing, Some(Remote::Webdav(old)) if !old.user.is_empty() && *old == remote);
        if password.is_empty() && !remote.user.is_empty() && !kept {
            return Err("Enter the password for this user".into());
        }
        let password = Some(password).filter(|p| !p.is_empty() && !remote.user.is_empty());
        Ok((Remote::Webdav(remote), password))
    }

    fn body(&self, field: &Field<'_>, _page: &Entity<SettingsPage>, _cx: &App) -> Div {
        let credentials = h_flex()
            .gap(px(12.))
            .child(field("User", &self.user))
            .child(field("Password", &self.password));
        v_flex().gap(px(11.)).child(field("URL", &self.url)).child(credentials)
    }
}
