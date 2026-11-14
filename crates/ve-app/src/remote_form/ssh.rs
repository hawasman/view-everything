//! The SSH tab of the Remote dialog.

use super::{Field, RemoteForm, set};
use crate::settings_page::SettingsPage;
use gpui_kit::component::input::InputState;
use gpui_kit::component::v_flex;
use gpui_kit::*;
use ve_core::Remote;

pub(super) struct SshForm {
    host: Entity<InputState>,
    path: Entity<InputState>,
}

impl SshForm {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let host = cx.new(|cx| InputState::new(window, cx).placeholder("user@host or ssh config alias"));
        let path = cx.new(|cx| InputState::new(window, cx).placeholder("/srv/backup"));
        Self { host, path }
    }
}

impl RemoteForm for SshForm {
    fn title(&self) -> &'static str {
        "SSH"
    }

    fn note(&self) -> &'static str {
        "Keys and ssh-agent only"
    }

    fn inputs(&self) -> Vec<&Entity<InputState>> {
        vec![&self.host, &self.path]
    }

    fn fill(&self, remote: &Remote, window: &mut Window, cx: &mut App) -> bool {
        let Remote::Ssh(remote) = remote else { return false };
        set(&self.host, &remote.host, window, cx);
        set(&self.path, &remote.path, window, cx);
        true
    }

    fn read(&self, _editing: Option<&Remote>, cx: &App) -> Result<(Remote, Option<String>), String> {
        let remote = Remote::new(self.host.read(cx).value().as_ref(), self.path.read(cx).value().as_ref())?;
        Ok((remote, None))
    }

    fn body(&self, field: &Field<'_>, _page: &Entity<SettingsPage>, _cx: &App) -> Div {
        let (host, path) = (field("Host", &self.host), field("Path", &self.path));
        v_flex().gap(px(11.)).child(host).child(path)
    }
}
