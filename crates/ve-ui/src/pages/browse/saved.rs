//! The Saved Queries dialog: save the current Query under a name, and apply, rename or delete the
//! saved ones. They live in the settings file, as in rc.1.

use rune::{Color, El, TextEdit, Tx, col, row, text};
use ve_engine::ui::Command;

use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind};
use crate::{commands, controls};

/// The saved Queries the list shows before it scrolls.
const LIST_H: f32 = 280.0;

/// The open dialog.
pub struct SavedDialog {
    pub name: TextEdit,
    /// The saved Query being renamed.
    renaming: Option<usize>,
    /// Why the last save or rename failed.
    error: Option<String>,
}

/// Opens the dialog.
pub fn open(s: &mut State) {
    s.browse.saved = Some(SavedDialog {
        name: TextEdit::new(""),
        renaming: None,
        error: None,
    });
}

fn close(s: &mut State) {
    s.browse.saved = None;
}

/// Writes the settings, as the Settings page does; a headless run never writes them.
fn persist(s: &mut State) -> Result<(), String> {
    let Some(engine) = s.engine.clone() else { return Ok(()) };
    s.settings
        .settings
        .save(|| engine.permissions().list())
        .map_err(|e| format!("Could not save settings: {e}"))
}

/// Save current (or Rename): the name field's text names the current Query (or the one renamed).
fn done(s: &mut State) {
    let Some(dialog) = &s.browse.saved else { return };
    let (name, renaming) = (dialog.name.text.clone(), dialog.renaming);
    let query = s.query.text.clone();
    let settings = &mut s.settings.settings;
    let outcome = match renaming {
        Some(i) => settings.rename_query(i, &name),
        None => settings.save_query(&name, &query),
    }
    .and_then(|()| persist(s));
    if let Some(dialog) = s.browse.saved.as_mut() {
        match outcome {
            Ok(()) => {
                dialog.renaming = None;
                dialog.name = TextEdit::new("");
                dialog.error = None;
            }
            Err(why) => dialog.error = Some(why),
        }
    }
}

fn apply(s: &mut State, i: usize) {
    let Some(text) = s.settings.settings.saved_queries.get(i).map(|q| q.query.clone()) else {
        return;
    };
    let _ = commands::run(s, Command::Query(text));
    close(s);
}

fn rename(s: &mut State, i: usize) {
    let Some(name) = s.settings.settings.saved_queries.get(i).map(|q| q.name.clone()) else {
        return;
    };
    if let Some(dialog) = s.browse.saved.as_mut() {
        dialog.renaming = Some(i);
        dialog.name = TextEdit::new(&name);
        dialog.error = None;
    }
}

fn delete(s: &mut State, i: usize) {
    s.settings.settings.delete_query(i);
    let outcome = persist(s);
    if let Some(dialog) = s.browse.saved.as_mut() {
        dialog.renaming = None;
        dialog.error = outcome.err();
    }
}

impl SavedDialog {
    pub fn view(&self, s: &State, window: (f32, f32), p: &Palette) -> El {
        let saved = &s.settings.settings.saved_queries;
        let renaming = self.renaming.filter(|&i| i < saved.len());
        let mut list = col().key("browse/saved/list").w_full();
        if saved.is_empty() {
            list = list.child(widgets::caption("Nothing saved yet.", p));
        }
        for (i, q) in saved.iter().enumerate() {
            let mut line = row()
                .key(format!("browse/saved/{i}"))
                .w_full()
                .min_h(theme::ROW_H)
                .gap(theme::INNER)
                .center_y()
                .child(
                    col()
                        .key(format!("browse/saved/{i}/apply"))
                        .role("button")
                        .label(q.name.as_str())
                        .grow(1.0)
                        .min_w(0.0)
                        .padding(theme::TIGHT)
                        .radius(theme::RADIUS_CHIP)
                        .hover(p.raised)
                        .on_press(move |s: &mut State| apply(s, i))
                        .child(text(q.name.as_str()).font(theme::BODY_STRONG).color(p.text).truncate())
                        .child(text(q.query.as_str()).font(theme::SMALL).color(p.muted).truncate()),
                )
                .child(widgets::button(
                    &format!("browse/saved/{i}/rename"),
                    "Rename",
                    if renaming == Some(i) { Kind::Secondary } else { Kind::Ghost },
                    false,
                    p,
                    move |s: &mut State, _: &mut Tx| rename(s, i),
                ))
                .child(widgets::button(
                    &format!("browse/saved/{i}/delete"),
                    "Delete",
                    Kind::Ghost,
                    false,
                    p,
                    move |s: &mut State, _: &mut Tx| delete(s, i),
                ));
            if i > 0 {
                line = line.border_sides([1.0, 0.0, 0.0, 0.0], p.rule);
            }
            list = list.child(line);
        }
        let field = controls::field("browse/saved/name", "Name", &self.name, "Name", false, p, |s: &mut State| {
            &mut s
                .browse
                .saved
                .get_or_insert_with(|| SavedDialog {
                    name: TextEdit::new(""),
                    renaming: None,
                    error: None,
                })
                .name
        })
        .on_submit(|s: &mut State, _: &mut Tx| done(s));
        let save = row()
            .w_full()
            .gap(theme::INNER)
            .center_y()
            .child(row().grow(1.0).min_w(0.0).child(controls::field_box(field, p)))
            .child(widgets::button(
                "browse/saved/save",
                if renaming.is_some() { "Rename" } else { "Save current" },
                Kind::Primary,
                false,
                p,
                |s: &mut State, _: &mut Tx| done(s),
            ));
        let hint = match (&self.error, renaming) {
            (Some(why), _) => text(why.as_str()).font(theme::SMALL).color(p.warning).wrap(),
            (None, Some(_)) => text("Type the new name, then Rename.").font(theme::SMALL).color(p.muted).wrap(),
            (None, None) => text("Saving under an existing name replaces that Query. Click a saved Query to apply it.")
                .font(theme::SMALL)
                .color(p.muted)
                .wrap(),
        };
        let body = col()
            .w_full()
            .gap(theme::GAP)
            .child(
                col()
                    .key("browse/saved/scroll")
                    .w_full()
                    .max_h(LIST_H)
                    .scroll(rune::ScrollSpec::default())
                    .fill(Color::TRANSPARENT)
                    .child(list),
            )
            .child(save)
            .child(hint);
        let footer = row().w_full().justify_end().child(controls::dialog_button(
            "browse/saved/close",
            "Close",
            Kind::Secondary,
            false,
            false,
            p,
            |s: &mut State, _: &mut Tx| close(s),
        ));
        controls::dialog("browse/saved", "Saved Queries", body, footer, window, p, close)
    }
}
