use std::path::Path;

use rune::{App, AppSpec, Env, Key, KeyEvent, Mods, Runtime};
use ve_core::{CategoryMap, EntryMeta, Index, Query, QueryContext, SyncState};
use ve_engine::view::FileOrder;
use ve_scan::SharedIndex;

use super::rows::{TREE_SORT, build_tree};
use super::*;
use crate::table::Rows;
use crate::{hooks, keys, shell};

/// `/v` holding `big/` (`a.bin` 300, `b.bin` 100) and `small.txt` (50).
fn index() -> (Index, [EntryId; 5]) {
    let dir = EntryMeta {
        is_dir: true,
        ..Default::default()
    };
    let file = |size: u64| EntryMeta {
        logical: size,
        on_disk: size,
        ..Default::default()
    };
    let mut index = Index::new();
    let volume = index.add_volume(Path::new("/v"), "ext4", "v", dir, SyncState::Walk);
    let root = index.volume(volume).unwrap().root;
    let big = index.insert(root, "big", dir);
    let a = index.insert(big, "a.bin", file(300));
    let b = index.insert(big, "b.bin", file(100));
    let small = index.insert(root, "small.txt", file(50));
    (index, [root, big, a, b, small])
}

fn view_of(index: &Index, text: &str) -> Arc<View> {
    let categories = CategoryMap::builtin();
    let ctx = QueryContext::new(categories.clone(), chrono::Local::now());
    let query = (!text.is_empty()).then(|| Query::parse(text, &ctx).unwrap());
    Arc::new(View::compute(index, text, query.as_ref(), &categories, &mut FileOrder::default()))
}

fn ask(view: Arc<View>, expanded: &[EntryId], new_query: bool) -> TreeAsk {
    TreeAsk {
        view,
        expanded: expanded.iter().copied().collect(),
        sort: TREE_SORT,
        new_query,
        reveal: None,
        selected: Vec::new(),
        cursor: None,
    }
}

fn names(rows: &TreeRows) -> Vec<String> {
    (0..rows.len() as u32).map(|id| rows.cell(id, 0).into_owned()).collect()
}

#[test]
fn the_tree_lists_open_folders_largest_first_and_sorts_siblings_under_their_folder() {
    let (index, [root, big, ..]) = index();
    let view = view_of(&index, "");
    let shared = SharedIndex::new(index);
    let built = build_tree(&shared, ask(view.clone(), &[root, big], false));
    assert_eq!(names(&built.rows), ["/v", "big", "a.bin", "b.bin", "small.txt"]);
    assert_eq!(
        built.rows.lead(0),
        Some(table::Lead {
            depth: 0,
            open: Some(true)
        })
    );
    assert_eq!(built.rows.lead(2), Some(table::Lead { depth: 2, open: None }));
    // Name ascending keeps every file under its folder.
    let by_name: Vec<String> = built
        .rows
        .sorted(0, false)
        .iter()
        .map(|&id| built.rows.cell(id, 0).into_owned())
        .collect();
    assert_eq!(by_name, ["/v", "big", "a.bin", "b.bin", "small.txt"]);
    let smallest_first: Vec<String> = built
        .rows
        .sorted(1, false)
        .iter()
        .map(|&id| built.rows.cell(id, 0).into_owned())
        .collect();
    assert_eq!(smallest_first, ["/v", "small.txt", "big", "b.bin", "a.bin"]);
    // A closed folder lists nothing under it.
    let closed = build_tree(&shared, ask(view, &[root], false));
    assert_eq!(names(&closed.rows), ["/v", "big", "small.txt"]);
    assert_eq!(closed.rows.lead(1).unwrap().open, Some(false));
}

#[test]
fn a_new_query_opens_the_folder_it_zooms_into_and_a_reveal_selects_its_entry() {
    let (index, [_, big, _, b, _]) = index();
    let view = view_of(&index, "\"/v/big/*\"");
    let shared = SharedIndex::new(index);
    let built = build_tree(&shared, ask(view.clone(), &[], true));
    assert_eq!(names(&built.rows), ["/v", "big", "a.bin", "b.bin"]);
    assert!(built.expanded.contains(&big));
    assert_eq!(built.scroll, Some(1), "the zoomed folder comes into view");

    let mut revealing = ask(view, &[], false);
    revealing.reveal = Some(b);
    let built = build_tree(&shared, revealing);
    assert_eq!(
        (built.select.as_slice(), built.cursor, built.scroll),
        ([3].as_slice(), Some(3), Some(3))
    );
}

#[test]
fn the_selection_survives_a_rebuild() {
    let (index, [root, big, a, ..]) = index();
    let view = view_of(&index, "");
    let shared = SharedIndex::new(index);
    let mut keep = ask(view, &[root, big], false);
    keep.selected = vec![a, big];
    keep.cursor = Some(a);
    let built = build_tree(&shared, keep);
    assert_eq!((built.select, built.cursor), (vec![2, 1], Some(2)));
}

fn runtime() -> Runtime<State> {
    let spec = AppSpec {
        poll: Some(hooks::poll),
        ..AppSpec::new("browse", theme::WINDOW, State::default, shell::view)
    };
    let mut rt = App::new(spec)
        .on_key_capture(keys::capture)
        .init(|| {
            let mut s = State::default();
            crate::scenes::SCENES.iter().find(|(n, _)| *n == "browse").expect("browse scene").1(&mut s);
            s
        })
        .headless_runtime(
            theme::WINDOW,
            Env {
                system_dark: false,
                scale: 1.0,
            },
        );
    rt.frame(0.0);
    rt.frame(0.016);
    rt
}

fn key(rt: &mut Runtime<State>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(0.016);
}

#[test]
fn the_scene_inspects_its_selected_row_with_facts() {
    let rt = runtime();
    let x = rt.state.selection.clone().expect("the scene selects a row");
    assert_eq!((x.kind, x.name.as_str()), ("Entry", "view-everything"));
    assert!(facts(&rt.state).iter().any(|(label, _)| label == "Files"));
    assert_eq!(crate::commands::status(&rt.state).selected_entries, 1);
}

#[test]
fn right_and_left_open_and_close_the_cursor_folder_and_the_chevron_toggles_too() {
    let mut rt = runtime();
    rt.click("browse/tree/r2");
    rt.frame(0.016);
    let entry = rt.state.browse.tree_rows.as_ref().unwrap().rows[2].entry;
    // `view-everything` is closed: Right opens it (a new tree is asked for), Left does nothing.
    key(&mut rt, Key::Left);
    assert!(!rt.state.browse.expanded.contains(&entry));
    key(&mut rt, Key::Right);
    assert!(rt.state.browse.expanded.contains(&entry));
    // `Data` is open: its chevron closes it.
    let data = rt.state.browse.tree_rows.as_ref().unwrap().rows[0].entry;
    rt.state.browse.expanded.insert(data);
    rt.click("browse/tree/toggle/0");
    rt.frame(0.016);
    assert!(!rt.state.browse.expanded.contains(&data));
    // A chevron does not select its row.
    assert_eq!(rt.state.browse.tree.as_ref().unwrap().selection().count(), 1);
}

#[test]
fn the_flat_list_and_the_tree_keep_their_own_selection() {
    let mut rt = runtime();
    rt.click("browse/lists/Flat list");
    rt.frame(0.016);
    assert!(!rt.state.browse.show_tree);
    // The scene has no flat list: the Inspector keeps the tree's Entry, and the tree its row.
    assert_eq!(rt.state.selection.as_ref().map(|x| x.name.as_str()), Some("view-everything"));
    rt.click("browse/lists/Tree");
    rt.frame(0.016);
    assert_eq!(rt.state.browse.tree.as_ref().unwrap().selection().count(), 1);
    assert_eq!(rt.state.selection.map(|x| x.name), Some("view-everything".to_owned()));
}

#[test]
fn saved_queries_save_apply_and_rename() {
    let mut rt = runtime();
    rt.state.query.replace_text("ext:pdf".to_owned());
    rt.click("browse/saved");
    rt.frame(0.016);
    assert!(crate::commands::status(&rt.state).dialogs.contains(&"Saved Queries".to_owned()));
    rt.state.browse.saved.as_mut().unwrap().name = rune::TextEdit::new("PDFs");
    rt.click("browse/saved/save");
    rt.frame(0.016);
    let saved = &rt.state.settings.settings.saved_queries;
    assert_eq!((saved[0].name.as_str(), saved[0].query.as_str()), ("PDFs", "ext:pdf"));
    // Esc is the dialog's: it closes and the Query stays.
    key(&mut rt, Key::Escape);
    assert!(rt.state.browse.saved.is_none());
    assert_eq!(rt.state.query.text, "ext:pdf");
    rt.state.query.replace_text(String::new());
    rt.click("browse/saved");
    rt.frame(0.016);
    rt.click("browse/saved/0/apply");
    rt.frame(0.016);
    assert_eq!(rt.state.query.text, "ext:pdf");
    assert!(rt.state.browse.saved.is_none());
}
