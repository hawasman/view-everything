//! The SSH tab of the Remote dialog.

use super::{Field, RemoteForm, set, value};
use crate::settings_page::SettingsPage;
use gpui_kit::component::input::InputState;
use gpui_kit::component::v_flex;
use gpui_kit::*;
use ve_core::Remote;
use ve_ui_model::remote_form::SshFields;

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
        SshFields::TITLE
    }

    fn note(&self) -> &'static str {
        SshFields::NOTE
    }

    fn inputs(&self) -> Vec<&Entity<InputState>> {
        vec![&self.host, &self.path]
    }

    fn fill(&self, remote: &Remote, window: &mut Window, cx: &mut App) -> bool {
        let Some(shown) = SshFields::show(remote) else { return false };
        set(&self.host, &shown.fields.host, window, cx);
        set(&self.path, &shown.fields.path, window, cx);
        true
    }

    fn read(&self, _editing: Option<&Remote>, cx: &App) -> Result<(Remote, Option<String>), String> {
        SshFields {
            host: value(&self.host, cx),
            path: value(&self.path, cx),
        }
        .read()
    }

    fn body(&self, field: &Field<'_>, _page: &Entity<SettingsPage>, _cx: &App) -> Div {
        let (host, path) = (field("Host", &self.host), field("Path", &self.path));
        v_flex().gap(px(11.)).child(host).child(path)
    }
}
