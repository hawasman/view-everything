use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use ve_core::{MANUAL_REFRESH, Remote};
use ve_engine::permissions::{Kind, Permission};
use ve_scan::VolumeInfo;

use ve_core::paths::APP_DIR;
pub use ve_core::paths::load_categories;

/// What `version` a settings file written now carries. Version 1 replaced the `live_helper` and
/// `start_at_login` booleans with Permission entries; version 2 added hidden folders to the
/// default Duplicate Exclusions.
pub const VERSION: u32 = 2;

/// User choices that outlive a session, stored as `settings.toml`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Settings {
    /// The settings format; a file without one predates Permissions (0).
    #[serde(default)]
    pub version: u32,
    /// Removable Volumes and network shares the user asked to index, by identity. A mount path from an older
    /// settings file still matches the Volume mounted there.
    #[serde(default)]
    pub include: Vec<String>,
    /// Fixed Volumes the user asked not to index, by identity.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Removable Volumes the user answered "Not now" to when offered, by identity.
    #[serde(default)]
    pub declined: Vec<String>,
    /// How often a walked Volume is re-walked while the app runs, in minutes, and how old its
    /// Last Synced may be before launch Catch-up re-walks it. Applies to Volumes without a
    /// refresh interval of their own.
    #[serde(default = "default_refresh_minutes")]
    pub refresh_minutes: u64,
    /// Per-Volume refresh interval in minutes, by identity.
    #[serde(default)]
    pub volume_refresh_minutes: BTreeMap<String, u64>,
    /// Light, Dark, or following the system.
    #[serde(default)]
    pub theme: ThemeChoice,
    /// The Remotes (SSH, S3 and FTP) the user added. Their refresh interval is in `volume_refresh_minutes`
    /// under their identity; Manual unless set.
    #[serde(default)]
    pub remotes: Vec<Remote>,
    /// The names the user gave Remotes, by identity. A Remote without one shows its address.
    #[serde(default)]
    pub remote_names: BTreeMap<String, String>,
    /// The Query behind the Dashboard's Recently modified table; the default when unset.
    #[serde(default)]
    pub recent_query: Option<String>,
    /// Whether the app asks GitHub Releases for a newer version, at most once a day.
    #[serde(default = "default_true")]
    pub update_checks: bool,
    /// When the last update check ran, in Unix seconds.
    #[serde(default)]
    pub last_update_check: Option<i64>,
    /// The approvals the user granted (Permissions): the Live updates helper, start at login,
    /// each agent's access to a Module. The Engine holds them while the app runs and is the one
    /// place they change.
    #[serde(default)]
    pub permissions: Vec<Permission>,
    /// Queries the user saved under a name, in the order saved.
    #[serde(default)]
    pub saved_queries: Vec<SavedQuery>,
    /// The Cleaner pre-ticks temporary files only when nothing in them changed for this many days.
    #[serde(default = "default_temp_days")]
    pub cleaner_temp_days: u64,
    /// The same for build artefacts, judged by the project's newest file.
    #[serde(default = "default_build_days")]
    pub cleaner_build_days: u64,
    /// A Query naming the files a Duplicate search leaves out (Duplicate Exclusions).
    #[serde(default = "default_duplicate_exclusions")]
    pub duplicate_exclusions: String,
    /// How many levels of folders the Treemap subdivides (Depth).
    #[serde(default = "default_treemap_depth")]
    pub treemap_depth: u8,
    /// What the Treemap's tiles are coloured by.
    #[serde(default)]
    pub treemap_colour_by: crate::treemap::ColourBy,
    /// Closing the window leaves the app running in the system tray (needs a tray).
    #[serde(default)]
    pub keep_in_tray: bool,
    /// Show no animations (Reduce motion); off follows the operating system.
    #[serde(default)]
    pub reduce_motion: bool,
    /// The global shortcut that opens the Launcher, e.g. `Alt+Space`.
    #[serde(default = "default_launcher_shortcut")]
    pub launcher_shortcut: String,
}

fn default_launcher_shortcut() -> String {
    crate::hotkey::DEFAULT.to_owned()
}

fn default_temp_days() -> u64 {
    7
}

fn default_build_days() -> u64 {
    30
}

fn default_treemap_depth() -> u8 {
    crate::treemap::DEFAULT_DEPTH
}

/// The Duplicate Exclusions term naming hidden folders and files: a path part starting with `.`.
pub const HIDDEN_FOLDERS: &str = "\"*/.*\"";

/// Dependency, build, VCS and package-cache folders: copies there are rarely worth a look.
const EXCLUDED_FOLDERS: [&str; 13] = [
    "node_modules",
    "target",
    ".venv",
    "venv",
    "vendor",
    ".git",
    "site-packages",
    "__pycache__",
    ".cargo/registry",
    ".npm",
    ".pnpm-store",
    ".gradle",
    ".m2",
];

/// The default Duplicate Exclusions before version 2: [`EXCLUDED_FOLDERS`] alone.
fn folders_only_exclusions() -> String {
    EXCLUDED_FOLDERS
        .iter()
        .map(|f| format!("\"*/{f}/*\""))
        .collect::<Vec<_>>()
        .join("|")
}

/// [`EXCLUDED_FOLDERS`] and hidden folders ([`HIDDEN_FOLDERS`]).
pub fn default_duplicate_exclusions() -> String {
    format!("{}|{HIDDEN_FOLDERS}", folders_only_exclusions())
}

/// `exclusions` without the [`HIDDEN_FOLDERS`] term, for the Duplicates page's "Show hidden": the
/// user's other terms stay. Text without the term is returned as it is.
pub fn exclusions_showing_hidden(exclusions: &str) -> String {
    let terms: Vec<&str> = exclusions.split('|').collect();
    if !terms.iter().any(|t| t.trim() == HIDDEN_FOLDERS) {
        return exclusions.to_owned();
    }
    terms
        .into_iter()
        .filter(|t| t.trim() != HIDDEN_FOLDERS)
        .collect::<Vec<_>>()
        .join("|")
}

fn default_true() -> bool {
    true
}

/// A Query kept under a name, to apply again from the Explorer.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedQuery {
    pub name: String,
    pub query: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

fn default_refresh_minutes() -> u64 {
    30
}

/// Slow, shared links make a re-walk expensive, so network shares are re-read less often.
const NETWORK_REFRESH_MINUTES: u64 = 120;

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: VERSION,
            include: Vec::new(),
            exclude: Vec::new(),
            declined: Vec::new(),
            refresh_minutes: default_refresh_minutes(),
            volume_refresh_minutes: BTreeMap::new(),
            theme: ThemeChoice::System,
            remotes: Vec::new(),
            remote_names: BTreeMap::new(),
            recent_query: None,
            update_checks: true,
            permissions: Vec::new(),
            last_update_check: None,
            saved_queries: Vec::new(),
            cleaner_temp_days: default_temp_days(),
            cleaner_build_days: default_build_days(),
            duplicate_exclusions: default_duplicate_exclusions(),
            treemap_depth: default_treemap_depth(),
            treemap_colour_by: Default::default(),
            keep_in_tray: false,
            reduce_motion: false,
            launcher_shortcut: default_launcher_shortcut(),
        }
    }
}

/// Under the home folder, outside hidden folders: no path part starts with a dot.
pub fn default_recent_query() -> String {
    match dirs::home_dir() {
        Some(home) => format!("\"{}/*\" !\"*/.*\"", home.display()),
        None => "!\"*/.*\"".to_owned(),
    }
}

/// Whether a settings key names `volume`: its identity, or (older files) its mount path.
fn names(key: &str, volume: &VolumeInfo) -> bool {
    key == volume.identity || Path::new(key) == volume.mount
}

impl Settings {
    /// Reads a settings file. In one older than [`VERSION`], a Live updates helper or start at
    /// login the user had switched on becomes a Permission granted before this version.
    pub fn from_toml(text: &str) -> Result<Settings, toml::de::Error> {
        #[derive(Deserialize)]
        struct Before {
            #[serde(default)]
            live_helper: bool,
            #[serde(default)]
            start_at_login: bool,
        }
        let mut settings: Settings = toml::from_str(text)?;
        if settings.version < 1 {
            let before: Before = toml::from_str(text)?;
            for (kind, on) in [(Kind::LiveHelper, before.live_helper), (Kind::StartAtLogin, before.start_at_login)] {
                if on && !settings.has(kind) {
                    settings.permissions.push(Permission::of(kind, None));
                }
            }
        }
        // Hidden folders join the default Duplicate Exclusions; a list the user wrote stays theirs.
        if settings.version < 2 && settings.duplicate_exclusions == folders_only_exclusions() {
            settings.duplicate_exclusions = default_duplicate_exclusions();
        }
        settings.version = VERSION;
        Ok(settings)
    }

    /// Whether a Permission of `kind` is granted.
    pub fn has(&self, kind: Kind) -> bool {
        self.permissions.iter().any(|p| p.kind == kind)
    }

    /// Local fixed Volumes are indexed unless excluded; removable ones and network shares only
    /// when included.
    pub fn is_indexed(&self, volume: &VolumeInfo) -> bool {
        if self.exclude.iter().any(|k| names(k, volume)) {
            false
        } else {
            !volume.opt_in() || self.include.iter().any(|k| names(k, volume))
        }
    }

    /// The Query behind Recently modified: the saved one, or the default.
    pub fn recent_query_text(&self) -> String {
        self.recent_query
            .as_ref()
            .filter(|q| !q.trim().is_empty())
            .cloned()
            .unwrap_or_else(default_recent_query)
    }

    /// Saves `query` as `name`; a name already in use (ignoring case) takes the new Query.
    pub fn save_query(&mut self, name: &str, query: &str) -> Result<(), String> {
        let (name, query) = (name.trim(), query.trim());
        if name.is_empty() {
            return Err("Name the Query first".into());
        }
        if query.is_empty() {
            return Err("The Query is empty".into());
        }
        match self.saved_queries.iter_mut().find(|q| q.name.eq_ignore_ascii_case(name)) {
            Some(saved) => saved.query = query.to_owned(),
            None => self.saved_queries.push(SavedQuery {
                name: name.to_owned(),
                query: query.to_owned(),
            }),
        }
        Ok(())
    }

    /// Gives the saved Query at `index` a new name, which no other may have (ignoring case).
    pub fn rename_query(&mut self, index: usize, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Name the Query first".into());
        }
        if self
            .saved_queries
            .iter()
            .enumerate()
            .any(|(i, q)| i != index && q.name.eq_ignore_ascii_case(name))
        {
            return Err(format!("There is already a saved Query named {name}"));
        }
        if let Some(saved) = self.saved_queries.get_mut(index) {
            saved.name = name.to_owned();
        }
        Ok(())
    }

    pub fn delete_query(&mut self, index: usize) {
        if index < self.saved_queries.len() {
            self.saved_queries.remove(index);
        }
    }

    /// Records whether the user wants `volume` indexed.
    pub fn set_indexed(&mut self, volume: &VolumeInfo, indexed: bool) {
        self.include.retain(|k| !names(k, volume));
        self.exclude.retain(|k| !names(k, volume));
        self.declined.retain(|k| !names(k, volume));
        match (volume.opt_in(), indexed) {
            (true, true) => self.include.push(volume.identity.clone()),
            (false, false) => self.exclude.push(volume.identity.clone()),
            _ => {}
        }
    }

    /// Remembers "Not now" for `volume`, so it is not offered again.
    pub fn decline(&mut self, volume: &VolumeInfo) {
        if !self.declined.contains(&volume.identity) {
            self.declined.push(volume.identity.clone());
        }
    }

    /// The Volumes in `now` that were not mounted `before` and are worth offering to index:
    /// opt-in (removable or a mounted network share), not indexed, not declined, and not
    /// already in the Index (`in_index`, by identity: a returning Offline Volume catches up on
    /// its own).
    pub fn index_offers(&self, before: &[VolumeInfo], now: &[VolumeInfo], in_index: impl Fn(&str) -> bool) -> Vec<VolumeInfo> {
        now.iter()
            .filter(|v| v.opt_in() && !self.is_indexed(v))
            .filter(|v| !before.iter().any(|b| b.identity == v.identity))
            .filter(|v| !self.declined.contains(&v.identity) && !in_index(&v.identity))
            .cloned()
            .collect()
    }

    /// Drops everything remembered about the Volume `identity`, also under its older
    /// mount-path key.
    pub fn forget(&mut self, identity: &str, mount: &Path) {
        let is = |k: &String| k == identity || Path::new(k) == mount;
        self.include.retain(|k| !is(k));
        self.exclude.retain(|k| !is(k));
        self.declined.retain(|k| !is(k));
        self.volume_refresh_minutes.retain(|k, _| !is(k));
    }

    /// The refresh interval of `volume`, in minutes.
    pub fn refresh_minutes_for(&self, volume: &VolumeInfo) -> u64 {
        self.volume_refresh_minutes.iter().find(|(k, _)| names(k, volume)).map_or_else(
            || {
                if volume.network {
                    NETWORK_REFRESH_MINUTES
                } else {
                    self.refresh_minutes
                }
            },
            |(_, m)| *m,
        )
    }

    /// Adds a Remote (the same one twice is one). Returns whether it was new.
    pub fn add_remote(&mut self, remote: Remote, refresh_minutes: u64) -> bool {
        // One Remote per identity: S3 and FTP ones that differ only in keys, profile or TLS are the
        // same Location, and the same keyring entry. The later one replaces the earlier.
        let id = remote.identity();
        let new = !self.remotes.contains(&remote);
        self.volume_refresh_minutes.insert(id.clone(), refresh_minutes);
        match self.remotes.iter().position(|r| r.identity() == id) {
            Some(at) => self.remotes[at] = remote,
            None => self.remotes.push(remote),
        }
        new
    }

    pub fn remove_remote(&mut self, remote: &Remote) {
        self.remotes.retain(|r| r != remote);
        self.volume_refresh_minutes.remove(&remote.identity());
        self.remote_names.remove(&remote.identity());
    }

    /// Sets or (empty) clears the name of `remote`.
    pub fn set_remote_name(&mut self, remote: &Remote, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            self.remote_names.remove(&remote.identity());
        } else {
            self.remote_names.insert(remote.identity(), name.to_owned());
        }
    }

    /// The name the user gave `remote`, if any.
    pub fn remote_name(&self, remote: &Remote) -> Option<&str> {
        self.remote_names.get(&remote.identity()).map(String::as_str)
    }

    /// What to show for `remote`: its name, else its address.
    pub fn remote_display_name(&self, remote: &Remote) -> String {
        remote.display_name(self.remote_name(remote))
    }

    /// Puts `new` where the Remote `old` was, with its refresh interval. A different Remote of the
    /// same identity as `new` is the same Location, and goes.
    pub fn replace_remote(&mut self, old: &Remote, new: Remote, refresh_minutes: u64) {
        let id = new.identity();
        self.volume_refresh_minutes.remove(&old.identity());
        self.remote_names.remove(&old.identity());
        self.volume_refresh_minutes.insert(id.clone(), refresh_minutes);
        self.remotes.retain(|r| r == old || r.identity() != id);
        match self.remotes.iter().position(|r| r == old) {
            Some(at) => self.remotes[at] = new,
            None => self.remotes.push(new),
        }
    }

    /// The refresh interval of a Remote, in minutes: Manual (0) unless chosen.
    pub fn remote_refresh_minutes(&self, remote: &Remote) -> u64 {
        self.volume_refresh_minutes.get(&remote.identity()).copied().unwrap_or(0)
    }

    /// The refresh interval of each of `volumes`, and of each Remote, by mount point.
    pub fn intervals(&self, volumes: &[VolumeInfo]) -> HashMap<PathBuf, Duration> {
        // ponytail: Manual (0) is an interval too long to ever come due.
        let every = |minutes: u64| {
            if minutes == 0 {
                MANUAL_REFRESH
            } else {
                Duration::from_secs(minutes * 60)
            }
        };
        volumes
            .iter()
            .map(|v| (v.mount.clone(), every(self.refresh_minutes_for(v))))
            .chain(
                self.remotes
                    .iter()
                    .map(|r| (PathBuf::from(r.identity()), every(self.remote_refresh_minutes(r)))),
            )
            .collect()
    }

    pub fn load() -> Result<Settings, String> {
        let Some(path) = settings_path() else {
            return Ok(Settings::default());
        };
        match fs::read_to_string(&path) {
            Ok(text) => Settings::from_toml(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Saves the settings with the Permissions `permissions` returns, read while no other save
    /// can run: a Permission the Engine dropped meanwhile is never written back.
    pub fn save(&mut self, permissions: impl FnOnce() -> Vec<Permission>) -> Result<(), String> {
        let _writing = WRITING.lock();
        self.permissions = permissions();
        self.write()
    }

    /// Writes `permissions` into the settings file, leaving the rest as it is there. A file that
    /// cannot be read is left alone rather than replaced with defaults.
    pub fn save_permissions(permissions: &[Permission]) -> Result<(), String> {
        let _writing = WRITING.lock();
        let mut settings = Settings::load()?;
        settings.permissions = permissions.to_vec();
        settings.write()
    }

    fn write(&self) -> Result<(), String> {
        let path = settings_path().ok_or("no configuration folder on this system")?;
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        write_file(&path, &text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Held while `settings.toml` is written. The Settings page and the Engine (through
/// [`Settings::save_permissions`]) both write it, from different threads.
static WRITING: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Replaces `path` whole, so a reader never sees half a file. A symlinked file is replaced where
/// the link points.
fn write_file(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let partial = path.with_extension("toml.partial");
    fs::write(&partial, text)?;
    fs::rename(&partial, &path)
}

fn settings_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join(APP_DIR).join("settings.toml"))
}

/// The user's own Cleanup Rules, next to `settings.toml`.
pub fn cleanup_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join(APP_DIR).join("cleanup.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ve_core::S3Remote;

    fn volume(mount: &str, removable: bool) -> VolumeInfo {
        VolumeInfo {
            mount: mount.into(),
            identity: format!("uuid:{mount}"),
            fs_type: "ext4".into(),
            label: String::new(),
            removable,
            network: false,
            read_only: false,
        }
    }

    fn share() -> VolumeInfo {
        VolumeInfo {
            identity: "share:nas.lan:/volume1/media".into(),
            fs_type: "nfs4".into(),
            network: true,
            ..volume("/mnt/nas", false)
        }
    }

    #[test]
    fn the_default_exclusions_parse_as_a_query() {
        let context = ve_core::QueryContext::new(ve_core::CategoryMap::builtin(), chrono::Local::now());
        assert!(ve_core::Query::parse(&default_duplicate_exclusions(), &context).is_ok());
    }

    #[test]
    fn a_v0_1_0_file_loads_with_the_new_defaults() {
        let s = Settings::from_toml("refresh_minutes = 30\n").unwrap();
        assert_eq!(s.duplicate_exclusions, default_duplicate_exclusions());
        assert_eq!(s.treemap_depth, default_treemap_depth());
        assert!(!s.keep_in_tray && s.permissions.is_empty());
    }

    #[test]
    fn an_unset_launcher_shortcut_takes_the_new_default_and_a_saved_alt_space_stays() {
        let unset = Settings::from_toml("refresh_minutes = 30\n").unwrap();
        assert_eq!(unset.launcher_shortcut, crate::hotkey::DEFAULT);
        assert_ne!(crate::hotkey::DEFAULT, "Alt+Space", "KRunner's on KDE");
        let saved = Settings::from_toml("launcher_shortcut = \"Alt+Space\"\n").unwrap();
        assert_eq!(saved.launcher_shortcut, "Alt+Space");
    }

    #[test]
    fn an_old_file_s_helper_and_start_at_login_become_permissions_granted_before_this_version() {
        let old = "live_helper = true\nstart_at_login = true\nkeep_in_tray = true\n";
        let s = Settings::from_toml(old).unwrap();
        let granted_before = |kind: Kind, subject: &str| Permission {
            kind,
            subject: subject.into(),
            granted_at: None,
            module: None,
            key: None,
        };
        let expected = vec![
            granted_before(Kind::LiveHelper, "ve-fanotify"),
            granted_before(Kind::StartAtLogin, "view-everything"),
        ];
        assert_eq!(s.permissions, expected);
        assert_eq!(s.version, VERSION);
        assert!(s.keep_in_tray);
        // Saved, the file holds the entries and no booleans; read again, nothing is added.
        let saved = toml::to_string_pretty(&s).unwrap();
        assert!(!saved.contains("live_helper =") && !saved.contains("start_at_login ="));
        assert_eq!(Settings::from_toml(&saved).unwrap().permissions, expected);
        // Switched off before, nothing is granted.
        assert!(Settings::from_toml("live_helper = false\n").unwrap().permissions.is_empty());
    }

    #[test]
    fn a_revoked_permission_stays_revoked_even_beside_a_stray_old_boolean() {
        let s = Settings::from_toml("version = 1\nlive_helper = true\n").unwrap();
        assert!(s.permissions.is_empty());
    }

    #[test]
    fn the_old_default_exclusions_gain_hidden_folders_and_a_users_own_list_stays() {
        let old_default = format!("version = 1\nduplicate_exclusions = '{}'\n", folders_only_exclusions());
        let s = Settings::from_toml(&old_default).unwrap();
        assert_eq!(s.duplicate_exclusions, default_duplicate_exclusions());
        assert_eq!(s.version, VERSION);
        let own = "version = 1\nduplicate_exclusions = '\"*/Backups/*\"'\n";
        assert_eq!(Settings::from_toml(own).unwrap().duplicate_exclusions, "\"*/Backups/*\"");
        // A version-2 file that took hidden folders out keeps them out.
        let v2 = format!("version = 2\nduplicate_exclusions = '{}'\n", folders_only_exclusions());
        assert_eq!(Settings::from_toml(&v2).unwrap().duplicate_exclusions, folders_only_exclusions());
    }

    #[test]
    fn showing_hidden_drops_only_the_hidden_folders_term() {
        assert_eq!(
            exclusions_showing_hidden(&default_duplicate_exclusions()),
            folders_only_exclusions()
        );
        assert_eq!(exclusions_showing_hidden("\"*/Backups/*\""), "\"*/Backups/*\"");
        assert_eq!(exclusions_showing_hidden("\"*/.*\" | ext:iso"), " ext:iso");
    }

    #[test]
    fn permissions_survive_a_save_with_grant_time_and_an_agent_s_module_and_key() {
        let mut s = Settings::default();
        s.permissions.push(Permission::of(Kind::StartAtLogin, Some(1_700_000_000)));
        s.permissions.push(Permission {
            kind: Kind::Agent,
            subject: "Claude".into(),
            granted_at: Some(1_700_000_100),
            module: Some("Files".into()),
            key: Some("0123abcd".into()),
        });
        let back = Settings::from_toml(&toml::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn a_network_share_is_opt_in_and_refreshes_every_two_hours() {
        let (nas, fixed) = (share(), volume("/", false));
        let mut s = Settings::default();
        assert!(!s.is_indexed(&nas));
        s.set_indexed(&nas, true);
        assert!(s.is_indexed(&nas) && s.exclude.is_empty());
        // Mounted elsewhere, it is the same share; its interval ignores the general default.
        let moved = VolumeInfo {
            mount: "/media/nas".into(),
            ..nas.clone()
        };
        assert!(s.is_indexed(&moved));
        assert_eq!(s.refresh_minutes_for(&moved), 120);
        assert_eq!(s.refresh_minutes_for(&fixed), 30);
        s.volume_refresh_minutes.insert(nas.identity.clone(), 10);
        assert_eq!(s.refresh_minutes_for(&nas), 10);
        s.set_indexed(&nas, false);
        assert!(s.include.is_empty() && !s.is_indexed(&nas));
    }

    #[test]
    fn an_s3_remote_is_saved_without_any_secret_and_an_ssh_one_still_loads() {
        let secret = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
        let s3 = S3Remote::new("bkt", "a/b", "minio.lan:9000", "us-east-1", true, "", "AKIAEXAMPLE").unwrap();
        let mut s = Settings::default();
        s.add_remote(Remote::S3(s3.clone()), 0);
        s.add_remote(Remote::new("me@box", "/srv").unwrap(), 60);
        let text = toml::to_string(&s).unwrap();
        // The typed secret is not a field of anything saved; only the key ID and the connection are.
        assert!(!text.contains(secret) && !text.to_lowercase().contains("secret"), "{text}");
        assert!(text.contains("access_key = \"AKIAEXAMPLE\""));
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back.remotes, s.remotes);
        assert_eq!(back.remotes[0], Remote::S3(s3));
        // A settings file from before S3 Remotes has only SSH ones, in their old shape.
        let old: Settings = toml::from_str("[[remotes]]\nhost = \"me@box\"\npath = \"/srv\"\n").unwrap();
        assert_eq!(old.remotes, [Remote::new("me@box", "/srv").unwrap()]);
    }

    #[test]
    fn a_remote_name_is_saved_by_identity_and_an_old_file_without_names_loads() {
        let remote = Remote::new("me@box", "/srv").unwrap();
        let mut s = Settings::default();
        s.add_remote(remote.clone(), 0);
        assert_eq!(s.remote_display_name(&remote), "me@box:/srv");
        s.set_remote_name(&remote, " Backup box ");
        let back: Settings = toml::from_str(&toml::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.remote_display_name(&remote), "Backup box");
        s.set_remote_name(&remote, "  ");
        assert!(s.remote_names.is_empty());
        let old: Settings = toml::from_str("[[remotes]]\nhost = \"me@box\"\npath = \"/srv\"\n").unwrap();
        assert_eq!(old.remote_display_name(&remote), "me@box:/srv");
        s.add_remote(remote.clone(), 0);
        s.set_remote_name(&remote, "x");
        s.remove_remote(&remote);
        assert!(s.remote_names.is_empty());
    }

    #[test]
    fn an_ftp_remote_is_saved_with_its_tls_mode_and_no_password_and_ssh_and_s3_still_load_beside_it() {
        let ftp = Remote::Ftp(ve_core::FtpRemote::new("ftp.example.com", 2121, "me", "/pub", ve_core::FtpTls::Plain).unwrap());
        let mut s = Settings::default();
        s.add_remote(ftp.clone(), 0);
        s.add_remote(Remote::new("me@box", "/srv").unwrap(), 60);
        s.add_remote(Remote::S3(S3Remote::new("bkt", "", "", "us-east-1", false, "", "").unwrap()), 0);
        let text = toml::to_string(&s).unwrap();
        assert!(
            !text.to_lowercase().contains("password") && !text.to_lowercase().contains("secret"),
            "{text}"
        );
        for field in [
            "host = \"ftp.example.com\"",
            "port = 2121",
            "user = \"me\"",
            "path = \"/pub\"",
            "tls = \"plain\"",
        ] {
            assert!(text.contains(field), "{field} in {text}");
        }
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back.remotes, s.remotes, "each Remote comes back as the kind it was");
        // TLS mode is Explicit unless the file says otherwise.
        let file: Settings = toml::from_str("[[remotes]]\nhost = \"h\"\nport = 21\nuser = \"u\"\npath = \"/\"\n").unwrap();
        assert_eq!(
            file.remotes,
            [Remote::Ftp(
                ve_core::FtpRemote::new("h", 21, "u", "/", ve_core::FtpTls::Explicit).unwrap()
            )]
        );
        assert_eq!(s.remote_refresh_minutes(&ftp), 0);
    }

    #[test]
    fn remotes_of_one_identity_replace_each_other() {
        let mut s = Settings::default();
        s.add_remote(Remote::S3(S3Remote::new("b", "", "", "us-east-1", false, "work", "").unwrap()), 0);
        s.add_remote(Remote::S3(S3Remote::new("b", "", "", "us-east-1", false, "", "AKIA").unwrap()), 60);
        assert_eq!(s.remotes.len(), 1);
        assert_eq!(
            s.remotes[0],
            Remote::S3(S3Remote::new("b", "", "", "us-east-1", false, "", "AKIA").unwrap())
        );
    }

    #[test]
    fn an_edited_remote_keeps_its_place_and_takes_its_interval_to_its_new_identity() {
        let (a, b, c) = (
            Remote::new("me@a", "/srv").unwrap(),
            Remote::new("me@b", "/srv").unwrap(),
            Remote::new("me@c", "/srv").unwrap(),
        );
        let mut s = Settings::default();
        for r in [&a, &b, &c] {
            s.add_remote(r.clone(), 60);
        }
        let moved = Remote::new("me@b", "/data").unwrap();
        s.replace_remote(&b, moved.clone(), 120);
        assert_eq!(s.remotes, [a.clone(), moved.clone(), c.clone()]);
        assert!(!s.volume_refresh_minutes.contains_key(&b.identity()));
        assert_eq!(s.remote_refresh_minutes(&moved), 120);
        // Edited into the Location of another Remote: one Remote, where the edited one was.
        s.replace_remote(&moved, c.clone(), 15);
        assert_eq!(s.remotes, [a, c.clone()]);
        assert_eq!(s.remote_refresh_minutes(&c), 15);
    }

    #[test]
    fn remotes_default_to_manual_and_keep_their_interval() {
        let remote = Remote::new("me@box", "/srv/backup").unwrap();
        let mut s = Settings::default();
        assert!(s.add_remote(remote.clone(), 0));
        assert!(!s.add_remote(remote.clone(), 120));
        assert_eq!(s.remotes.len(), 1);
        let back: Settings = toml::from_str(&toml::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        let key = PathBuf::from("ssh:me@box:/srv/backup");
        assert_eq!(back.intervals(&[])[&key], Duration::from_secs(120 * 60));
        s.volume_refresh_minutes.clear();
        assert_eq!(s.intervals(&[])[&key], MANUAL_REFRESH);
        s.remove_remote(&remote);
        assert!(s.remotes.is_empty() && s.intervals(&[]).is_empty());
        // An older settings file has no Remotes.
        assert!(toml::from_str::<Settings>("include = []").unwrap().remotes.is_empty());
    }

    #[test]
    fn volume_choices_and_other_settings_survive_a_save() {
        let (fixed, usb) = (volume("/", false), volume("/mnt/usb", true));
        let mut s = Settings::default();
        assert!(s.is_indexed(&fixed) && !s.is_indexed(&usb));
        s.set_indexed(&fixed, false);
        s.set_indexed(&usb, true);
        s.refresh_minutes = 5;
        s.volume_refresh_minutes.insert(usb.identity.clone(), 90);
        s.theme = ThemeChoice::Dark;
        let back: Settings = toml::from_str(&toml::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        assert!(!back.is_indexed(&fixed) && back.is_indexed(&usb));
        assert_eq!(back.refresh_minutes_for(&fixed), 5);
        assert_eq!(back.refresh_minutes_for(&usb), 90);
        let intervals = back.intervals(&[fixed.clone(), usb.clone()]);
        assert_eq!(intervals[&usb.mount], Duration::from_secs(90 * 60));
        // Restoring the default leaves no override behind.
        s.set_indexed(&fixed, true);
        assert!(s.exclude.is_empty());
    }

    #[test]
    fn a_remounted_volume_keeps_its_choices_and_forget_drops_them() {
        let mut usb = volume("/mnt/usb", true);
        let mut s = Settings::default();
        s.set_indexed(&usb, true);
        s.volume_refresh_minutes.insert(usb.identity.clone(), 90);
        // Plugged in elsewhere: same identity, so same choices.
        usb.mount = "/run/media/me/usb".into();
        assert!(s.is_indexed(&usb));
        assert_eq!(s.refresh_minutes_for(&usb), 90);
        // A settings file from before identities named it by mount path.
        let old: Settings = toml::from_str("include = [\"/run/media/me/usb\"]").unwrap();
        assert!(old.is_indexed(&usb));

        s.forget(&usb.identity, &usb.mount);
        assert!(!s.is_indexed(&usb));
        assert!(s.include.is_empty() && s.volume_refresh_minutes.is_empty());
    }

    #[test]
    fn a_new_removable_volume_is_offered_until_the_user_says_not_now() {
        let (usb, disk) = (volume("/mnt/usb", true), volume("/mnt/data", false));
        let mut s = Settings::default();
        let offers = |s: &Settings, before: &[VolumeInfo], known: bool| s.index_offers(before, &[usb.clone(), disk.clone()], |_| known);
        // Newly mounted, never seen: offered. A fixed Volume is indexed already, never offered.
        assert_eq!(offers(&s, &[], false), vec![usb.clone()]);
        // Already mounted before this change, or already in the Index (returning): no prompt.
        assert!(offers(&s, std::slice::from_ref(&usb), false).is_empty());
        assert!(offers(&s, &[], true).is_empty());
        // "Not now" is remembered by identity, also across a save and at another mount path.
        s.decline(&usb);
        let back: Settings = toml::from_str(&toml::to_string_pretty(&s).unwrap()).unwrap();
        assert!(offers(&back, &[], false).is_empty());
        let moved = VolumeInfo {
            mount: "/run/media/usb".into(),
            ..usb.clone()
        };
        assert!(back.index_offers(&[], &[moved], |_| false).is_empty());
        // Accepting later (Settings tick) clears the answer; Forget drops it too.
        s.set_indexed(&usb, true);
        assert!(s.declined.is_empty() && s.is_indexed(&usb));
        s.decline(&usb);
        s.forget(&usb.identity, &usb.mount);
        assert!(s.declined.is_empty());
    }

    #[test]
    fn the_recent_query_defaults_to_home_outside_hidden_folders_and_persists() {
        use ve_core::{Candidate, CategoryMap, Query, QueryContext};
        let default = Settings::default();
        let context = QueryContext::new(CategoryMap::builtin(), chrono::Local::now());
        let query = Query::parse(&default.recent_query_text(), &context).unwrap();
        // Candidates carry match paths, which use `/` on every OS (see Index::write_match_path).
        let home = dirs::home_dir().expect("a home folder").display().to_string().replace('\\', "/");
        let holds = |path: &str| {
            let name = path.rsplit('/').next().unwrap();
            query.matches(&Candidate {
                name,
                path: Some(path),
                is_dir: false,
                logical: 0,
                modified: 0,
                ..Default::default()
            })
        };
        assert!(holds(&format!("{home}/Documents/a.pdf")));
        assert!(!holds(&format!("{home}/.cache/a.pdf")));
        assert!(!holds(&format!("{home}/Projects/.git/config")));
        assert!(!holds("/var/lib/other/a.pdf"));
        // An edited Query is saved with the settings and read back.
        let edited = Settings {
            recent_query: Some("type:video".into()),
            ..default
        };
        let back: Settings = toml::from_str(&toml::to_string_pretty(&edited).unwrap()).unwrap();
        assert_eq!(back.recent_query_text(), "type:video");
        // A blank one means the default again.
        assert_eq!(
            Settings {
                recent_query: Some("  ".into()),
                ..back
            }
            .recent_query_text(),
            default_recent_query()
        );
    }

    #[test]
    fn saved_queries_are_saved_renamed_deleted_and_persist() {
        let mut s = Settings::default();
        assert!(s.save_query("  ", "type:video").is_err());
        assert!(s.save_query("Videos", "  ").is_err());
        s.save_query("Videos", "type:video").unwrap();
        s.save_query(" Big ", "size:>1gb").unwrap();
        // The same name (any case) takes the new Query instead of adding a second.
        s.save_query("videos", "type:video size:>1gb").unwrap();
        assert_eq!(s.saved_queries.len(), 2);
        assert_eq!(s.saved_queries[0].query, "type:video size:>1gb");
        assert_eq!(s.saved_queries[1].name, "Big");
        // Rename keeps the Query, and refuses another saved Query's name.
        assert!(s.rename_query(1, "VIDEOS").is_err());
        s.rename_query(1, "Huge").unwrap();
        s.rename_query(1, "huge").unwrap();
        assert_eq!(
            s.saved_queries[1],
            SavedQuery {
                name: "huge".into(),
                query: "size:>1gb".into()
            }
        );
        // They survive a restart: saved with the settings, read back, and absent in older files.
        let back: Settings = toml::from_str(&toml::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(back.saved_queries, s.saved_queries);
        assert!(toml::from_str::<Settings>("").unwrap().saved_queries.is_empty());
        let mut back = back;
        back.delete_query(0);
        back.delete_query(9);
        assert_eq!(back.saved_queries.len(), 1);
        assert_eq!(back.saved_queries[0].name, "huge");
    }
}
