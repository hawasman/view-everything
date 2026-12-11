use std::path::Path;

use ve_core::{EntryMeta, SyncState};
use ve_scan::VolumeInfo;

use super::*;

fn dir() -> EntryMeta {
    EntryMeta {
        is_dir: true,
        ..Default::default()
    }
}

#[test]
fn a_folder_takes_what_is_under_it_and_read_only_or_offline_volumes_block_the_trash() {
    let file = EntryMeta {
        on_disk: 4096,
        ..Default::default()
    };
    let mut index = Index::new();
    let vol = index.add_volume(Path::new("/mnt/ro"), "ext4", "uuid:ro", dir(), SyncState::Walk);
    let root = index.volume(vol).unwrap().root;
    let folder = index.insert(root, "a", dir());
    let inner = index.insert(folder, "f", file);
    assert_eq!(top_level(&index, &[inner, folder]), vec![folder]);

    let mut info = VolumeInfo {
        mount: "/mnt/ro".into(),
        identity: "uuid:ro".into(),
        fs_type: "ext4".into(),
        label: String::new(),
        removable: false,
        network: false,
        read_only: true,
    };
    assert!(trash::blocker(&index, std::slice::from_ref(&info), inner).is_some());
    info.read_only = false;
    assert_eq!(trash::blocker(&index, std::slice::from_ref(&info), inner), None);
    assert!(
        trash::blocker(&index, std::slice::from_ref(&info), root).is_some(),
        "a whole Volume"
    );
    index.set_mount(vol, None);
    assert!(trash::blocker(&index, &[info], inner).unwrap().starts_with("Offline Volume"));
}

#[test]
fn a_finished_trash_says_what_moved_what_was_gone_and_what_failed() {
    let one = [std::path::PathBuf::from("/a/b.txt")];
    assert_eq!(trash::message(&one, 0, None), "Moved /a/b.txt to the Trash.");
    let two = [one[0].clone(), "/a/c".into()];
    assert_eq!(
        trash::message(&two, 2, Some("denied".into())),
        "Moved 2 items to the Trash. 2 items were already gone and left the Index. Not moved: denied"
    );
    assert_eq!(trash::message(&[], 1, None), "1 item was already gone and left the Index.");
}

#[test]
fn work_off_the_ui_thread_lands_on_the_next_poll() {
    let (tx, rx) = std::sync::mpsc::channel();
    later(
        "test",
        || 41 + 1,
        move |s, n| {
            s.actions.note = Some(n.to_string());
            let _ = tx.send(());
        },
    );
    let mut s = State::default();
    // The job is queued once the thread is done; poll runs it on this (the UI) thread.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while rx.try_recv().is_err() && std::time::Instant::now() < deadline {
        poll(&mut s);
        std::thread::yield_now();
    }
    assert_eq!(s.actions.note.as_deref(), Some("42"));
}

#[test]
fn status_names_the_open_trash_dialog() {
    let mut s = State::default();
    s.actions.trash = Some(TrashAsk::scene(vec!["/a".into(), "/b".into()], 8192));
    assert_eq!(crate::commands::status(&s).dialogs, ["Move these items to Trash?"]);
    assert!(s.actions.is_open());
}
