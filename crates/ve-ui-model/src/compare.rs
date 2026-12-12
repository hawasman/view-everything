//! Reading "Compare with" off the Moment: which Snapshot Browse compares the Index with.

use chrono::{Local, NaiveDate, TimeZone as _};
use ve_core::snapshot::Change;
use ve_engine::format::size;
use ve_engine::tasks::{TaskKind, Tasks};
use ve_engine::timeline::Moment;

/// Whether a comparison the user asked for (a Task, not a quiet recompute) is running.
pub fn user_compare_running(tasks: &Tasks) -> bool {
    tasks.is_running(TaskKind::Compare)
}

/// The Moment a Snapshot's tick on the dock stands for: midday of its date.
pub fn moment_of(date: NaiveDate) -> Moment {
    let noon = date.and_hms_opt(12, 0, 0).expect("midday exists");
    let time = Local
        .from_local_datetime(&noon)
        .earliest()
        .map_or_else(|| noon.and_utc().timestamp(), |t| t.timestamp());
    Moment::At(time)
}

/// The Snapshot Files shows at `moment`: none while Live, otherwise the one whose date is
/// nearest the Moment's day (the earlier of two as near). `dates` is newest first.
pub fn nearest_snapshot(dates: &[NaiveDate], moment: Moment) -> Option<NaiveDate> {
    let Moment::At(time) = moment else { return None };
    let day = Local.timestamp_opt(time, 0).earliest()?.date_naive();
    dates.iter().rev().copied().min_by_key(|&d| (d - day).num_days().abs())
}

/// What the tree's Change column says of a folder: `+1.2 GB`, `−300 MB`, `+4 GB new`; nothing
/// when it did not change.
pub fn change_text(change: Change) -> String {
    let (sign, bytes) = if change.on_disk < 0 {
        ('−', change.on_disk.unsigned_abs())
    } else {
        ('+', change.on_disk as u64)
    };
    match (change.new, bytes) {
        (true, _) => format!("+{} new", size(bytes)),
        (false, 0) => String::new(),
        _ => format!("{sign}{}", size(bytes)),
    }
}

#[cfg(test)]
mod tests {
    use ve_engine::tasks::{Outcome, TaskKind, Tasks};

    #[test]
    fn only_a_compare_task_makes_the_control_busy() {
        let tasks = Tasks::new();
        assert!(!super::user_compare_running(&tasks));
        let other = tasks.begin(TaskKind::Trash, "x".into(), false);
        assert!(!super::user_compare_running(&tasks));
        let task = tasks.begin(TaskKind::Compare, "Compare with 2026-01-01".into(), true);
        assert!(super::user_compare_running(&tasks));
        task.finish(Outcome::Cancelled);
        other.finish(Outcome::Cancelled);
        assert!(!super::user_compare_running(&tasks));
    }

    fn day(text: &str) -> chrono::NaiveDate {
        text.parse().unwrap()
    }

    /// A local time on `date`.
    fn at(date: &str, hour: u32) -> super::Moment {
        use chrono::TimeZone as _;
        let local = day(date).and_hms_opt(hour, 30, 0).unwrap();
        super::Moment::At(chrono::Local.from_local_datetime(&local).earliest().unwrap().timestamp())
    }

    #[test]
    fn the_change_column_signs_sizes_and_marks_new_folders() {
        use ve_core::snapshot::Change;
        let change = |on_disk, new| Change {
            logical: on_disk,
            on_disk,
            new,
        };
        assert_eq!(super::change_text(change(0, false)), "");
        assert_eq!(super::change_text(change(512, false)), "+512 B");
        assert_eq!(super::change_text(change(-512, false)), "−512 B");
        assert_eq!(super::change_text(change(0, true)), "+0 B new");
    }

    #[test]
    fn files_shows_the_snapshot_nearest_the_moment() {
        let dates = [day("2026-10-30"), day("2026-10-20"), day("2026-10-10")];
        assert_eq!(super::nearest_snapshot(&dates, super::Moment::Live), None);
        assert_eq!(super::nearest_snapshot(&dates, at("2026-10-30", 9)), Some(day("2026-10-30")));
        assert_eq!(super::nearest_snapshot(&dates, at("2026-11-01", 23)), Some(day("2026-10-30")));
        assert_eq!(super::nearest_snapshot(&dates, at("2026-10-24", 1)), Some(day("2026-10-20")));
        // Five days from either: the earlier.
        assert_eq!(super::nearest_snapshot(&dates, at("2026-10-15", 12)), Some(day("2026-10-10")));
        assert_eq!(super::nearest_snapshot(&[], at("2026-10-15", 12)), None);
    }

    #[test]
    fn a_snapshot_tick_maps_back_to_its_own_snapshot() {
        let dates = [day("2026-10-30"), day("2026-10-29"), day("2026-10-28")];
        for &date in &dates {
            assert_eq!(super::nearest_snapshot(&dates, super::moment_of(date)), Some(date));
        }
    }
}
