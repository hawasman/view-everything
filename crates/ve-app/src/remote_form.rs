//! The Remote dialog's fields, one module per Remote kind. [`RemoteForms::new`] lists the kinds
//! in the order of the dialog's tabs: the one place in the app that names them all.

mod azure;
mod ftp;
mod s3;
mod ssh;
mod webdav;

use crate::settings_page::SettingsPage;
use gpui_kit::component::input::InputState;
use gpui_kit::*;
use ve_core::Remote;

/// Lays out one labelled field of the dialog.
pub(crate) type Field<'a> = dyn Fn(&'static str, &Entity<InputState>) -> Div + 'a;

/// One Remote kind's tab of the Remote dialog.
trait RemoteForm {
    /// The tab's title; `VE_DIALOG_TAB` names a tab by it, in lower case.
    fn title(&self) -> &'static str;

    /// The note in the dialog's footer.
    fn note(&self) -> &'static str;

    /// Its text fields, to empty them and to forget a Test when one changes.
    fn inputs(&self) -> Vec<&Entity<InputState>>;

    /// Puts the secret's placeholder and the switches back as for a new Remote; the text fields
    /// are emptied apart.
    fn reset(&self, _window: &mut Window, _cx: &mut App) {}

    /// Shows `remote` in the fields if it is this kind, and says whether it was. A secret is not
    /// shown, only said to be kept.
    fn fill(&self, remote: &Remote, window: &mut Window, cx: &mut App) -> bool;

    /// The Remote typed in and the secret typed for it, if any. `editing` is the Remote the
    /// dialog edits: where the kind allows, its secret stays when none is typed.
    fn read(&self, editing: Option<&Remote>, cx: &App) -> Result<(Remote, Option<String>), String>;

    /// The fields, laid out; `page` is told when a switch changes.
    fn body(&self, field: &Field<'_>, page: &Entity<SettingsPage>, cx: &App) -> Div;
}

/// The Remote dialog's forms, one per Remote kind, in the order of its tabs.
pub(crate) struct RemoteForms {
    forms: Vec<Box<dyn RemoteForm>>,
    titles: Vec<&'static str>,
}

impl RemoteForms {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let forms: Vec<Box<dyn RemoteForm>> = vec![
            Box::new(ssh::SshForm::new(window, cx)),
            Box::new(s3::S3Form::new(window, cx)),
            Box::new(ftp::FtpForm::new(window, cx)),
            Box::new(webdav::WebdavForm::new(window, cx)),
            Box::new(azure::AzureForm::new(window, cx)),
        ];
        let titles = forms.iter().map(|f| f.title()).collect();
        RemoteForms { forms, titles }
    }

    /// The tabs' titles, in order.
    pub(crate) fn titles(&self) -> &[&'static str] {
        &self.titles
    }

    /// The tab titled `title`, in any case.
    pub(crate) fn tab_titled(&self, title: &str) -> Option<usize> {
        self.titles.iter().position(|t| t.eq_ignore_ascii_case(title))
    }

    /// The text fields of every tab.
    pub(crate) fn inputs(&self) -> impl Iterator<Item = &Entity<InputState>> {
        self.forms.iter().flat_map(|f| f.inputs())
    }

    /// Empties every tab, as for a new Remote.
    pub(crate) fn clear(&self, window: &mut Window, cx: &mut App) {
        for form in &self.forms {
            for input in form.inputs() {
                set(input, "", window, cx);
            }
            form.reset(window, cx);
        }
    }

    /// Shows `remote` in the tab of its kind, and returns that tab.
    pub(crate) fn fill(&self, remote: &Remote, window: &mut Window, cx: &mut App) -> Option<usize> {
        self.forms.iter().position(|f| f.fill(remote, window, cx))
    }

    /// The Remote typed in on tab `tab`, with the secret typed for it (none typed: `None`).
    pub(crate) fn read(&self, tab: usize, editing: Option<&Remote>, cx: &App) -> Result<(Remote, Option<String>), String> {
        self.forms[tab].read(editing, cx)
    }

    /// The fields of tab `tab`, laid out.
    pub(crate) fn body(&self, tab: usize, field: &Field<'_>, page: &Entity<SettingsPage>, cx: &App) -> Div {
        self.forms[tab].body(field, page, cx)
    }

    /// The footer note of tab `tab`.
    pub(crate) fn note(&self, tab: usize) -> &'static str {
        self.forms[tab].note()
    }
}

pub(crate) fn set(input: &Entity<InputState>, text: &str, window: &mut Window, cx: &mut App) {
    input.update(cx, |i, cx| i.set_value(text, window, cx));
}

/// The text typed in `input`.
fn value(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().to_string()
}

/// Sets the placeholder of a secret field: kept already, or to be kept.
fn secret_hint(input: &Entity<InputState>, kept: bool, window: &mut Window, cx: &mut App) {
    let hint = ve_ui_model::remote_form::secret_hint(kept);
    input.update(cx, |i, cx| i.set_placeholder(hint, window, cx));
}
