//! An agent's Cleanup Plan through the `Engine` handle: `files.cleanables` lists the Cleanables in
//! capped pages, a Cleanup Plan names only Cleanables the Cleaner holds now (Admin only ones and
//! Remotes are refused with their paths), and applying rechecks each row and runs the Clean Task
//! on the confirmed ones that are still as proposed.

use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ve_core::{CategoryMap, EntryMeta, Remote};
use ve_engine::agents::{Agent, Module, Reason, Refusal};
use ve_engine::cleaner::{self, Ages};
use ve_engine::proposals::{Change, Dropped, Status, Why};
use ve_engine::tasks::TaskKind;
use ve_engine::{Config, Engine, Phase};
use ve_scan::VolumeInfo;

const T0: i64 = 1_800_000_000;
const RULE: &str = "Rust build artefacts";

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn volume(mount: &Path) -> VolumeInfo {
    VolumeInfo {
        mount: mount.to_path_buf(),
        identity: "uuid:fixture".into(),
        fs_type: "ext4".into(),
        label: "fixture".into(),
        removable: false,
        network: false,
        read_only: false,
    }
}

/// A Rust project `name` under `mount` whose build artefacts take `blocks` 4 KiB blocks; its
/// `target` folder, the Cleanable.
fn project(mount: &Path, name: &str, blocks: usize) -> PathBuf {
    let target = mount.join(name).join("target");
    fs::create_dir_all(target.join("debug")).unwrap();
    fs::write(mount.join(name).join("Cargo.toml"), "[package]").unwrap();
    fs::write(target.join("debug").join("app"), vec![b'x'; blocks * 4096]).unwrap();
    target
}

/// The Engine indexing `mount` (Proposals kept in `data`), once the Cleaner has looked there
/// with the built-in rules and those of `rules_path`.
fn start(data: &Path, mount: &Path, rules_path: Option<PathBuf>) -> Engine {
    let engine = Engine::start(
        Config {
            index_path: Some(data.join("index.bin")),
            mounted: vec![volume(mount)],
            volumes: vec![volume(mount)],
            remotes: Vec::new(),
            intervals: Default::default(),
            categories: CategoryMap::builtin(),
            live_helper: false,
        },
        Arc::new(|| {}),
    );
    wait_for("the first Sync", || {
        !engine.is_busy() && matches!(engine.shared.status.lock().phase, Phase::Idle)
    });
    engine.shared.cleaner.configure(rules_path, vec![volume(mount)], Ages::default());
    look_again(&engine);
    engine
}

/// Has the Cleaner look again now, and waits for its answer.
fn look_again(engine: &Engine) {
    let before = engine.cleanables().version;
    engine.shared.cleaner.look_again();
    wait_for("the Cleaner's look", || {
        cleaner::refresh(&engine.shared);
        engine.cleanables().version > before
    });
}

/// A fixture folder kept out of the temp folder, which a Cleanup Rule matches whole.
fn fixture() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let mount = root.path().canonicalize().unwrap();
    (root, mount)
}

fn agent(name: &str) -> Agent {
    Agent {
        name: name.into(),
        key: format!("{name}-key"),
    }
}

/// `agent` may read Files and propose in it.
fn approved(engine: &Engine, agent: &Agent) {
    for refused in [
        engine.agents().read(Module::Files, agent, "files.cleanables", Value::Null, T0),
        engine.agents().propose(agent, "files.proposal", json!({ "id": 1 }), T0),
    ] {
        let refused = refused.unwrap_err();
        assert_eq!(refused.reason, Reason::ApprovalPending, "{refused:?}");
        engine.agents().approve(refused.code.as_deref().unwrap(), T0).unwrap();
    }
}

fn cleanables(engine: &Engine, agent: &Agent, arguments: Value) -> Value {
    engine
        .agents()
        .read(Module::Files, agent, "files.cleanables", arguments, T0)
        .unwrap()
}

fn propose(engine: &Engine, agent: &Agent, targets: &[(&str, &Path)], now: i64) -> Result<Value, Refusal> {
    let named: Vec<Value> = targets.iter().map(|(rule, path)| json!({ "rule": rule, "path": path })).collect();
    engine.agents().propose(
        agent,
        "files.propose_cleanup",
        json!({ "cleanables": named, "reason": "Build output of\nold projects" }),
        now,
    )
}

#[test]
fn an_agent_lists_cleanables_in_capped_pages() {
    let (data, (_root, mount)) = (tempfile::tempdir().unwrap(), fixture());
    let small = project(&mount, "small", 1);
    let large = project(&mount, "large", 8);
    let middle = project(&mount, "middle", 4);
    let engine = start(data.path(), &mount, None);
    let claude = agent("Claude");
    approved(&engine, &claude);

    let first = cleanables(&engine, &claude, json!({ "limit": 2 }));
    assert_eq!(
        (first["total"].as_u64(), first["own"].as_u64(), first["admin_only"].as_u64()),
        (Some(3), Some(3), Some(0))
    );
    assert_eq!((first["limit"].as_u64(), first["next_cursor"].as_str()), (Some(2), Some("2")));
    assert_eq!(first["looking"], false);
    let paths = |answer: &Value| -> Vec<PathBuf> {
        answer["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| PathBuf::from(r["path"].as_str().unwrap()))
            .collect()
    };
    assert_eq!(paths(&first), [large.clone(), middle], "largest first");
    let row = &first["rows"][0];
    assert_eq!(
        (
            row["rule"].as_str(),
            row["group"].as_str(),
            row["admin_only"].as_bool(),
            row["estimated"].as_bool()
        ),
        (Some(RULE), Some("Build Artefacts"), Some(false), Some(false))
    );
    assert!(row["on_disk_size"].as_u64().unwrap() >= 8 * 4096, "{row}");

    let rest = cleanables(&engine, &claude, json!({ "limit": 2, "cursor": "2" }));
    assert_eq!((paths(&rest), rest["next_cursor"].clone()), (vec![small], Value::Null));
    let capped = cleanables(&engine, &claude, json!({ "limit": 100_000 }));
    assert_eq!(capped["limit"].as_u64(), Some(ve_engine::agents::MAX_LIMIT as u64));
    let bad = engine
        .agents()
        .read(Module::Files, &claude, "files.cleanables", json!({ "cursor": "x" }), T0)
        .unwrap_err();
    assert_eq!(bad.reason, Reason::BadArguments);
    assert!(large.exists(), "listing changes nothing");
    engine.shutdown();
}

#[test]
fn a_cleanup_plan_names_only_current_cleanables_and_never_a_remote() {
    let (data, (_root, mount)) = (tempfile::tempdir().unwrap(), fixture());
    let target = project(&mount, "proj", 1);
    let engine = start(data.path(), &mount, None);
    let remote_file = {
        let mut index = engine.shared.index.write();
        let remote = index.add_remote(&Remote::new("me@backup", "/srv").unwrap());
        let root = index.volume(remote).unwrap().root;
        let folder = index.insert(root, "target", EntryMeta::default());
        index.path(folder)
    };
    let claude = agent("Claude");
    approved(&engine, &claude);
    let manifest = mount.join("proj").join("Cargo.toml");
    let text = |p: &Path| p.to_string_lossy().into_owned();

    let remote = propose(&engine, &claude, &[(RULE, &target), (RULE, &remote_file)], T0).unwrap_err();
    assert_eq!((remote.reason, remote.paths), (Reason::Remote, vec![text(&remote_file)]));
    let not_one = propose(&engine, &claude, &[(RULE, &target), (RULE, &manifest)], T0).unwrap_err();
    assert_eq!(
        (not_one.reason, not_one.paths.clone()),
        (Reason::NotCleanable, vec![text(&manifest)])
    );
    assert!(not_one.message.contains("files.cleanables lists them"), "{}", not_one.message);
    let other_rule = propose(&engine, &claude, &[("Node modules", &target)], T0).unwrap_err();
    assert_eq!((other_rule.reason, other_rule.paths), (Reason::NotCleanable, vec![text(&target)]));
    assert!(engine.proposals().list(T0).is_empty(), "a refused Cleanup Plan is not submitted");

    let proposed = propose(&engine, &claude, &[(RULE, &target), (RULE, &target)], T0).unwrap();
    assert_eq!(
        (proposed["change"].as_str(), proposed["status"].as_str(), proposed["rows"].as_u64()),
        (Some("clean"), Some("pending"), Some(1))
    );
    assert!(proposed["message"].as_str().unwrap().contains("nothing has been cleaned"));
    let proposal = engine.proposals().list(T0).pop().unwrap();
    assert_eq!(
        (proposal.change, proposal.reason.as_str()),
        (Change::Clean, "Build output of old projects")
    );
    assert_eq!(proposal.rows[0].rule.as_deref(), Some(RULE));
    assert!(target.exists(), "proposing changes nothing");
    engine.shutdown();
}

/// What root owns is Admin only: an agent cannot propose it, and is told why.
#[cfg(unix)]
#[test]
fn an_admin_only_cleanable_is_refused_with_a_reason() {
    use std::os::unix::fs::MetadataExt as _;
    let mount = Path::new("/etc/ssl");
    let (data, mine) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap(),
    );
    let me = fs::metadata(mine.path()).unwrap().uid();
    // Needs a small root-owned folder and a user other than root.
    if me == 0 || !fs::metadata(mount).is_ok_and(|m| m.is_dir() && m.uid() == 0) {
        eprintln!("skipped: needs /etc/ssl owned by root and a user other than root");
        return;
    }
    let rules = mine.path().join("cleanup.toml");
    fs::write(
        &rules,
        "[[rule]]\nname = \"Root's\"\ngroup = \"cache\"\nquery = 'parent:\"/etc/ssl\"'\nfiles = true\n",
    )
    .unwrap();
    let engine = start(data.path(), mount, Some(rules));
    let claude = agent("Claude");
    approved(&engine, &claude);
    let listed = cleanables(&engine, &claude, json!({ "limit": 200 }));
    let theirs = listed["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rule"] == "Root's")
        .expect("an Admin only Cleanable")
        .clone();
    assert_eq!(theirs["admin_only"], true);
    let path = PathBuf::from(theirs["path"].as_str().unwrap());

    let refused = propose(&engine, &claude, &[("Root's", &path)], T0).unwrap_err();
    assert_eq!(
        (refused.reason, refused.paths.clone()),
        (Reason::AdminOnly, vec![path.to_string_lossy().into_owned()])
    );
    assert!(refused.message.contains("Admin only"), "{}", refused.message);
    assert!(engine.proposals().list(T0).is_empty());
    engine.shutdown();
}

#[test]
fn applying_rechecks_each_row_and_runs_the_clean_task_on_the_rest() {
    let (data, (_root, mount)) = (tempfile::tempdir().unwrap(), fixture());
    let keep = project(&mount, "keep", 1);
    let changed = project(&mount, "changed", 1);
    let gone = project(&mount, "gone", 1);
    let deleted = project(&mount, "deleted", 1);
    let unticked = project(&mount, "unticked", 1);
    let engine = start(data.path(), &mount, None);
    let claude = agent("Claude");
    approved(&engine, &claude);
    let all = [&keep, &changed, &gone, &deleted, &unticked];
    let named: Vec<(&str, &Path)> = all.iter().map(|p| (RULE, p.as_path())).collect();
    let id = propose(&engine, &claude, &named, T0).unwrap()["id"].as_u64().unwrap();

    // Since proposed: one grew, one left the Index.
    {
        let mut index = engine.shared.index.write();
        let app = index.find_path(&changed.join("debug").join("app")).unwrap();
        let grown = EntryMeta {
            on_disk: 1 << 20,
            ..index.meta(app)
        };
        index.update(app, grown);
        let folder = index.find_path(&gone).unwrap();
        index.remove(folder);
    }
    // No look_again: checking waits for the Cleaner to look at these changes itself, so the
    // grown Cleanable is never cleaned on an earlier look's size.
    let check = engine.proposals().check(id, T0 + 10).unwrap();
    // One leaves the disk after the check: applying finds it gone, whether Live updates (FSEvents,
    // ReadDirectoryChangesW) took it out of the Index meanwhile or the Clean Task finds it missing.
    fs::remove_dir_all(&deleted).unwrap();
    assert_eq!(
        check.dropped,
        [
            Dropped {
                path: changed.clone(),
                why: Why::Changed
            },
            Dropped {
                path: gone.clone(),
                why: Why::Vanished
            },
        ]
    );
    let confirmed: Vec<PathBuf> = check.keep.iter().map(|r| r.path.clone()).filter(|p| *p != unticked).collect();
    let applied = engine.proposals().apply(id, &confirmed, T0 + 20).unwrap();
    assert_eq!((applied.status, applied.answered_at), (Status::Applied, Some(T0 + 20)));
    let outcome = applied.outcome.unwrap();
    assert_eq!(outcome.cleaned, std::slice::from_ref(&keep));
    assert!(outcome.trashed.is_empty() && outcome.failed.is_empty(), "{outcome:?}");
    assert_eq!(
        outcome.dropped,
        [
            Dropped {
                path: changed.clone(),
                why: Why::Changed
            },
            Dropped {
                path: gone.clone(),
                why: Why::Vanished
            },
            Dropped {
                path: deleted.clone(),
                why: Why::Vanished
            },
        ]
    );
    assert_eq!(outcome.left_out, std::slice::from_ref(&unticked));

    // Removed from disk and Index by the Clean Task; the rest stays.
    assert!(!keep.exists() && keep.parent().unwrap().join("Cargo.toml").exists());
    for stays in [&changed, &gone, &unticked] {
        assert!(stays.exists(), "{} stays", stays.display());
    }
    assert!(engine.shared.index.read().find_path(&keep).is_none());
    let task = &engine.shared.tasks.finished()[0];
    assert_eq!((task.kind, task.label.as_str()), (TaskKind::Clean, "Clean 2 Cleanables"));

    // The agent reads the outcome; a second answer is refused.
    let read = engine
        .agents()
        .propose(&claude, "files.proposal", json!({ "id": id }), T0 + 30)
        .unwrap();
    assert_eq!((read["status"].as_str(), read["change"].as_str()), (Some("applied"), Some("clean")));
    assert_eq!(read["outcome"]["cleaned"], json!([keep]));
    assert!(
        engine
            .proposals()
            .apply(id, &confirmed, T0 + 31)
            .unwrap_err()
            .contains("already applied")
    );
    engine.shutdown();
}
