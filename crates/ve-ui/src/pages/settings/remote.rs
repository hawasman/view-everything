//! The Remote dialog: SSH, S3, FTP, WebDAV or Azure details for a read-only Remote, to add one or
//! to edit one. Test tries the details before they are saved.

use rune::{El, TextEdit, Tx, col, row, text};
use ve_core::Remote;

use super::{Menu, SettingsPage, commit, later, select};
use crate::controls;
use crate::remote_form::{RemoteForms, TITLES};
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind};

/// What the dialog's Test found for the details typed in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Check {
    #[default]
    Idle,
    Running,
    Passed,
    Failed(String),
}

/// The Remote dialog's state: open or not, the Remote it edits, and what is typed in it.
#[derive(Default)]
pub struct RemoteDialog {
    pub open: bool,
    /// The Remote being edited; `None` adds one.
    editing: Option<Remote>,
    /// The tab shown, an index into `TITLES`.
    tab: usize,
    name: TextEdit,
    /// Its sync interval, in minutes; 0 is Manual.
    pub minutes: u64,
    pub forms: RemoteForms,
    check: Check,
    /// Counts Tests and changes to the details, so a Test that ends after either is not shown.
    check_run: u64,
    /// Why the last Save failed.
    error: Option<String>,
}

impl RemoteDialog {
    /// The details changed: what the last Test found was for the old ones.
    pub fn forget_check(&mut self) {
        self.check_run += 1;
        self.check = Check::Idle;
        self.error = None;
    }

    /// Puts `remote`'s details in the fields, tab and sync interval; `None` empties them.
    fn fill(&mut self, remote: Option<&Remote>, page: &ve_ui_model::settings::Settings) {
        self.forms.clear();
        self.name = TextEdit::new(remote.and_then(|r| page.remote_name(r)).unwrap_or(""));
        self.minutes = remote.map_or(0, |r| page.remote_refresh_minutes(r));
        if let Some(tab) = remote.and_then(|r| self.forms.fill(r)) {
            self.tab = tab;
        }
    }
}

/// Opens the dialog to add a Remote (`None`) or to edit `editing`. An Add after an Edit starts
/// empty; an Add after a cancelled Add keeps what was typed.
pub fn open(s: &mut State, editing: Option<Remote>) {
    let page = &mut s.settings;
    if editing.is_some() || page.remote.editing.is_some() {
        page.remote.fill(editing.as_ref(), &page.settings);
    }
    page.remote.editing = editing;
    page.remote.forget_check();
    page.remote.open = true;
    page.menu = None;
}

fn close(s: &mut State) {
    s.settings.remote.open = false;
    if s.settings.menu == Some(Menu::Dialog) {
        s.settings.menu = None;
    }
}

/// The Remote typed in, with the secret typed for it (none typed: `None`).
fn typed(d: &RemoteDialog) -> Result<(Remote, Option<String>), String> {
    d.forms.read(d.tab, d.editing.as_ref())
}

/// Adds the Remote, or puts it in place of the one being edited, with its sync interval, and has
/// it indexed. A typed secret is kept under the Remote's identity; with none typed, an edited
/// Remote's secret moves with it to a new identity.
fn save_remote(page: &mut SettingsPage, remote: Remote, secret: Option<String>) -> Result<(), String> {
    let id = remote.identity();
    let old = page.remote.editing.clone();
    let moved = old.as_ref().filter(|o| o.has_secret() && o.identity() != id);
    match (&secret, moved) {
        (Some(secret), _) => ve_scan::remote::store_secret(&id, secret)?,
        (None, Some(o)) if remote.has_secret() => match ve_scan::remote::read_secret(&o.identity()) {
            Ok(secret) => ve_scan::remote::store_secret(&id, &secret)?,
            Err(why) if remote.needs_secret() => return Err(format!("Enter the secret again: {why}")),
            Err(_) => {}
        },
        _ => {}
    }
    if let Some(o) = &old
        && o.has_secret()
        && (o.identity() != id || !remote.has_secret())
    {
        ve_scan::remote::forget_secret(o);
    }
    let minutes = page.remote.minutes;
    let named = remote.clone();
    match &old {
        Some(o) => page.settings.replace_remote(o, remote, minutes),
        None => {
            page.settings.add_remote(remote, minutes);
        }
    }
    let name = page.remote.name.text.clone();
    page.settings.set_remote_name(&named, &name);
    page.remote.editing = None;
    Ok(())
}

fn save(s: &mut State, tx: &mut Tx) {
    if s.engine.is_none() {
        // A headless run keeps no secrets and writes no settings.
        return close(s);
    }
    let saved = typed(&s.settings.remote).and_then(|(remote, secret)| save_remote(&mut s.settings, remote, secret));
    match saved {
        Ok(()) => {
            let settings = s.settings.settings.clone();
            s.settings.remote.fill(None, &settings);
            close(s);
            commit(s, tx);
        }
        Err(why) => s.settings.remote.error = Some(why),
    }
}

/// Tests the details typed in, off the UI thread, and shows what it found.
fn test(s: &mut State, tx: &mut Tx) {
    let d = &mut s.settings.remote;
    d.check_run += 1;
    let run = d.check_run;
    let (remote, secret) = match typed(d) {
        Ok(typed) => typed,
        Err(why) => {
            d.check = Check::Failed(why);
            return;
        }
    };
    d.check = Check::Running;
    // With none typed, an edited Remote's secret is still filed under its old identity until saved.
    let kept = d.editing.as_ref().filter(|o| o.has_secret()).map(Remote::identity);
    later(
        s,
        tx,
        "Remote test",
        move || {
            let secret = secret.or_else(|| kept.and_then(|id| ve_scan::remote::read_secret(&id).ok()));
            ve_scan::remote::check(&remote, secret.as_deref()).map_err(|e| e.to_string())
        },
        move |s, result, _| {
            let d = &mut s.settings.remote;
            if d.check_run == run {
                d.check = match result {
                    Ok(()) => Check::Passed,
                    Err(why) => Check::Failed(why),
                };
            }
        },
    );
}

pub fn view(page: &SettingsPage, window: (f32, f32), p: &Palette) -> El {
    let d = &page.remote;
    let editing = d.editing.is_some();
    let title = if editing { "Edit Remote" } else { "Add Remote" };
    let mut body = col().w_full().gap(theme::GAP).child(
        text("Remotes are read-only: listed and sized, never changed, no Trash.")
            .w_full()
            .wrap()
            .font(theme::BODY)
            .color(p.muted),
    );
    // An edited Remote stays the kind it is.
    if !editing {
        body = body.child(controls::segmented(
            "remote/kind",
            &TITLES,
            d.tab,
            p,
            |s: &mut State, i, _: &mut Tx| {
                s.settings.remote.tab = i;
                s.settings.remote.forget_check();
            },
        ));
    }
    body = body
        .child(controls::labelled(
            "Name (optional)",
            controls::field(
                "remote/name",
                "Name",
                &d.name,
                "Shown instead of the address",
                false,
                p,
                |s: &mut State| &mut s.settings.remote.name,
            ),
            p,
        ))
        .child(d.forms.body(d.tab, p))
        .child(
            col()
                .gap(theme::INNER)
                .child(text("Sync").font(theme::BODY_STRONG).color(p.text))
                .child(select(Menu::Dialog, "Sync interval", d.minutes, page, p)),
        );
    let outcome = match &d.check {
        Check::Idle => None,
        Check::Running => Some((p.muted, "Testing the connection…".to_owned())),
        Check::Passed => Some((p.text, "Connected: the Remote can be read.".to_owned())),
        Check::Failed(why) => Some((p.negative, why.clone())),
    };
    if let Some((color, line)) = outcome {
        body = body.child(text(line).key("remote/check").w_full().wrap().font(theme::BODY).color(color));
    }
    if let Some(error) = &d.error {
        body = body.child(
            text(error.as_str())
                .key("remote/error")
                .w_full()
                .wrap()
                .font(theme::BODY)
                .color(p.negative),
        );
    }
    let footer = row()
        .w_full()
        .gap(theme::INNER)
        .center_y()
        .child(
            text(RemoteForms::note(d.tab))
                .font(theme::SMALL)
                .color(p.muted)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
        .child(widgets::button(
            "remote/cancel",
            "Cancel",
            Kind::Secondary,
            false,
            p,
            |s: &mut State, _: &mut Tx| close(s),
        ))
        .child(widgets::button(
            "remote/test",
            "Test",
            Kind::Secondary,
            d.check == Check::Running,
            p,
            test,
        ))
        .child(widgets::button(
            "remote/save",
            if editing { "Save" } else { "Add Remote" },
            Kind::Primary,
            false,
            p,
            save,
        ));
    controls::dialog("remote/dialog", title, body, footer, window, p, close)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ve_ui_model::settings::Settings;

    #[test]
    fn an_add_after_an_edit_starts_empty_and_after_a_cancelled_add_keeps_the_typing() {
        let mut s = State::default();
        let nas = Remote::new("me@nas", "/srv").unwrap();
        s.settings.settings = Settings::default();
        s.settings.settings.add_remote(nas.clone(), 60);
        open(&mut s, Some(nas.clone()));
        assert_eq!(s.settings.remote.forms.ssh.host.text, "me@nas");
        assert_eq!(s.settings.remote.minutes, 60);
        close(&mut s);
        open(&mut s, None);
        assert_eq!(s.settings.remote.forms.ssh.host.text, "");
        s.settings.remote.forms.ssh.host.replace_text("typed@host".to_owned());
        close(&mut s);
        open(&mut s, None);
        assert_eq!(s.settings.remote.forms.ssh.host.text, "typed@host");
    }
}
