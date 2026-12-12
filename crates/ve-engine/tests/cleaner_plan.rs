//! The Cleaner's rules the Cleaner page relies on: when a Cleanable was last used, which are
//! pre-ticked, which a filter shows, and what Clean does with each, as the page says it will.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use ve_core::{CategoryMap, EntryId, Query, QueryContext};
use ve_engine::cleaner::rules::{self, Cleanable, RECENT_DAYS, Rule};
use ve_engine::cleaner::{self, Ages};
use ve_scan::VolumeInfo;

const DAY: i64 = 86_400 * 1_000_000_000;

fn rule(name: &str) -> Arc<Rule> {
    rules::load(None)
        .rules
        .into_iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("no built-in rule {name}"))
}

fn cleanable(rule_name: &str, path: &str, on_disk: u64, newest: i64) -> Cleanable {
    Cleanable {
        rule: rule(rule_name),
        path: path.into(),
        entry: EntryId(0),
        on_disk,
        exts: Vec::new(),
        newest,
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_nanos_opt().unwrap()
}

#[test]
fn nothing_used_in_the_last_seven_days_is_pre_ticked_whatever_the_age_limits() {
    let now = now();
    let temp = |days_old: i64| cleanable("User temp folder", "/tmp/x", 1, now - days_old * DAY);
    // An age limit of 1 day would tick a 3-day-old temp folder, but it was used this week.
    assert!(temp(3).recently_used(now));
    assert!(!temp(3).pre_ticked(now, 1, 1));
    assert!(temp(RECENT_DAYS as i64 + 1).pre_ticked(now, 1, 1));
    assert!(!temp(RECENT_DAYS as i64 + 1).recently_used(now));
    // The age limit still holds past the 7 days.
    assert!(!temp(20).pre_ticked(now, 30, 30));
    assert!(temp(31).pre_ticked(now, 30, 30));
    // Build artefacts follow their own limit; caches and unknown ages never tick.
    let build = |days_old: i64| cleanable("Rust build artefacts", "/p/target", 1, now - days_old * DAY);
    let cache = if cfg!(windows) {
        "Windows cache folder"
    } else {
        "User cache folder"
    };
    assert!(!cleanable(cache, "/c", 1, now - 400 * DAY).pre_ticked(now, 1, 1));
    assert!(!build(5).pre_ticked(now, 1, 1));
    assert!(build(31).pre_ticked(now, 7, 30));
    let unknown = cleanable("User temp folder", "/tmp/y", 1, 0);
    assert!(!unknown.pre_ticked(now, 1, 1) && !unknown.recently_used(now));
    assert_eq!(build(31).last_used(), now - 31 * DAY);
}

#[test]
fn a_filter_matches_a_cleanable_by_path_size_and_last_use() {
    let now = now();
    let context = QueryContext::new(CategoryMap::builtin(), chrono::Local::now());
    let q = |text: &str| Query::parse(text, &context).unwrap();
    let old = cleanable("Rust build artefacts", "/home/me/src/engine/target", 4 << 30, now - 60 * DAY);
    let fresh = cleanable("node_modules", "/home/me/src/site/node_modules", 600 << 20, now - 3 * DAY);
    let shown = |text: &str| -> Vec<bool> { [&old, &fresh].iter().map(|c| c.matches(&q(text))).collect() };
    assert_eq!(shown("since:30d"), [false, true]);
    assert_eq!(shown("!since:30d"), [true, false]);
    // Text finds the project's folder, not only the Cleanable's own name.
    assert_eq!(shown("engine"), [true, false]);
    assert_eq!(shown("at:/home/me/src/site"), [false, true]);
    assert_eq!(shown("size:>1gb"), [true, false]);
    assert_eq!(shown(""), [true, true]);
    assert!(Query::parse("since:soon", &context).is_err());
}

fn volume(mount: &Path) -> VolumeInfo {
    VolumeInfo {
        mount: mount.to_path_buf(),
        identity: "uuid:cleaner-plan".into(),
        fs_type: "ext4".into(),
        label: "fixture".into(),
        removable: false,
        network: false,
        read_only: false,
    }
}

#[test]
fn clean_does_what_the_steps_say() {
    let root = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let mount = root.path().canonicalize().unwrap();
    let project = mount.join("proj");
    fs::create_dir_all(project.join("target/debug")).unwrap();
    fs::write(project.join("Cargo.toml"), "[package]").unwrap();
    fs::write(project.join("target/debug/app"), b"x").unwrap();
    let target: PathBuf = project.join("target");

    let c = Cleanable {
        path: target.clone(),
        ..cleanable("Rust build artefacts", "/", 1, now())
    };
    let ages = Ages {
        temp_days: 7,
        build_days: 30,
    };
    let plan = cleaner::plan([&c], ages, now());
    // Used just now: not ticked for age, so no age recheck is promised.
    assert_eq!(rules::steps(&plan[0], false), [format!("Removes {} permanently", target.display())]);
    let outcome = rules::clean(&plan, &[volume(&mount)], &|_| {});
    assert_eq!(outcome.removed, std::slice::from_ref(&target));
    assert!(outcome.skipped.is_empty() && outcome.commands.is_empty());
    assert!(!target.exists() && project.join("Cargo.toml").exists());

    // Ticked for being old: the steps say it is skipped if the project changed since.
    let old = Cleanable {
        newest: now() - 40 * DAY,
        ..c.clone()
    };
    let plan = cleaner::plan([&old], ages, now());
    assert_eq!(
        rules::steps(&plan[0], false),
        [
            format!("Removes {} permanently", target.display()),
            "Skipped if anything in its project changed in the last 30 days".to_owned()
        ]
    );
    assert_eq!(
        rules::steps(&plan[0], true),
        [
            format!("Removes {} with admin rights", target.display()),
            "Skipped if anything in its project changed in the last 30 days".to_owned()
        ]
    );

    // A command rule runs its argv where it was found.
    let npm = cleanable("npm cache", "/home/me/.npm", 1, 0);
    let plan = cleaner::plan([&npm], ages, now());
    assert_eq!(
        rules::steps(&plan[0], false),
        [format!("Runs {} in /home/me/.npm", npm.rule.argv_text())]
    );
}
