//! Small JSON files under `%APPDATA%\Sweep`: settings, last scan, history.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::model::{CleanOutcome, ScanResult};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub roots: Vec<String>,
    pub name_exclusions: Vec<String>,
    pub path_exclusions: Vec<String>,
    pub age_days: u32,
    pub dry_run: bool,
    /// Start Sweep in the tray (no window) when the user signs in to Windows.
    pub autostart: bool,
    /// Remind (toast) once the pre-ticked total reaches this many GB (GiB,
    /// as the UI shows sizes). At least 1.
    pub reminder_gb: u32,
    /// Move what Sweep deletes itself to the Recycle Bin instead of deleting
    /// it permanently (spec: delete mode; permanent by default).
    pub recycle: bool,
    /// Look for a new version of Sweep once a day (installing always waits
    /// for the user).
    pub auto_update: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            roots: std::env::var("USERPROFILE").map(|p| vec![p]).unwrap_or_default(),
            name_exclusions: vec![],
            path_exclusions: vec![],
            age_days: 30,
            dry_run: false,
            autostart: true,
            reminder_gb: 20,
            recycle: false,
            auto_update: true,
        }
    }
}

impl Settings {
    /// Trimmed, blank entries dropped; every root and path exclusion must be
    /// an absolute path (`C:\code`, `\\srv\share`), never relative to the
    /// working folder.
    pub fn cleaned(self) -> Result<Settings, String> {
        let tidy = |v: Vec<String>| -> Vec<String> {
            v.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).map(String::from).collect()
        };
        let full = |v: &[String]| -> Result<(), String> {
            match v.iter().find(|r| !Path::new(r).is_absolute()) {
                Some(bad) => Err(format!("Not a full folder path: {bad}")),
                None => Ok(()),
            }
        };
        let roots = tidy(self.roots);
        full(&roots)?;
        // A relative exclusion would protect a folder under the working
        // folder, not the one the user meant.
        let path_exclusions = tidy(self.path_exclusions);
        full(&path_exclusions)?;
        Ok(Settings {
            roots,
            name_exclusions: tidy(self.name_exclusions),
            path_exclusions,
            reminder_gb: self.reminder_gb.max(1),
            ..self
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub at: i64,
    pub path: String,
    pub outcome: CleanOutcome,
    pub dry_run: bool,
    /// Which clean the item was part of (absent in lines written before 1.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

/// The clean log as the History page reads it: totals over every line, and
/// only the newest `limit` entries (the log only grows).
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRead {
    /// Newest first.
    pub entries: Vec<HistoryEntry>,
    /// Lines that couldn't be read (a line still being written is not one).
    pub skipped: usize,
    /// Older entries were left out.
    pub truncated: bool,
    /// Bytes freed by real cleans (freed, and the freed part of partial ones).
    pub freed: u64,
    /// Bytes real cleans moved to the Recycle Bin.
    pub binned: u64,
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Store { dir }
    }

    pub fn default_dir() -> PathBuf {
        dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("Sweep")
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// Missing or corrupt (backed up) -> defaults. Any other read error is
    /// returned: scanning with defaults would drop the user's exclusions.
    pub fn load_settings(&self) -> io::Result<Settings> {
        Ok(load_json(&self.file("settings.json"))?.unwrap_or_default())
    }

    pub fn save_settings(&self, s: &Settings) -> io::Result<()> {
        save_json(&self.file("settings.json"), s)
    }

    /// Removes temp files a crashed save left behind (`<name>.json.<pid>.<n>.tmp`).
    /// Only ones a minute old or more: a fresh one may be a save in progress.
    pub fn remove_stale_temp_files(&self) {
        let Ok(rd) = fs::read_dir(&self.dir) else { return };
        let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        for e in rd.filter_map(Result::ok) {
            let name = e.file_name().to_string_lossy().into_owned();
            let ours = is_our_temp_name(&name);
            let stale = e
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t < cutoff);
            if ours && stale && e.file_type().is_ok_and(|t| t.is_file()) {
                let _ = fs::remove_file(e.path());
            }
        }
    }

    pub fn load_last_scan(&self) -> Option<ScanResult> {
        load_json(&self.file("last-scan.json")).ok().flatten()
    }

    pub fn save_last_scan(&self, r: &ScanResult) -> io::Result<()> {
        save_json(&self.file("last-scan.json"), r)
    }

    /// The daily-scan and reminder record (`schedule.json`). Missing or
    /// corrupt (backed up) -> defaults; unreadable -> `Err`.
    pub fn load_schedule(&self) -> io::Result<crate::reminder::ScheduleState> {
        Ok(load_json(&self.file("schedule.json"))?.unwrap_or_default())
    }

    pub fn save_schedule(&self, s: &crate::reminder::ScheduleState) -> io::Result<()> {
        save_json(&self.file("schedule.json"), s)
    }

    /// Marks that an update is being installed: the next start opens the
    /// window even if it was a sign-in start (the installer restarts Sweep
    /// with the arguments it had, and the user was looking at it).
    pub fn set_update_marker(&self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        fs::write(self.file("update-pending"), b"")
    }

    /// Removes the marker; `true` if it was there.
    pub fn take_update_marker(&self) -> bool {
        fs::remove_file(self.file("update-pending")).is_ok()
    }

    /// Reads `history.jsonl`. Missing -> empty. A last line without its
    /// newline is a write in progress: left out, not counted as unreadable.
    pub fn read_history(&self, limit: usize) -> io::Result<HistoryRead> {
        use std::io::BufRead;
        let f = match fs::File::open(self.file("history.jsonl")) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(HistoryRead::default()),
            Err(e) => return Err(e),
        };
        let mut reader = io::BufReader::new(f);
        let mut out = HistoryRead::default();
        let mut newest = std::collections::VecDeque::with_capacity(limit.min(4096));
        let mut buf = Vec::new();
        loop {
            buf.clear();
            if reader.read_until(b'\n', &mut buf)? == 0 {
                break;
            }
            if buf.last() != Some(&b'\n') {
                break;
            }
            let line = String::from_utf8_lossy(&buf);
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Ok(e) = serde_json::from_str::<HistoryEntry>(line) else {
                out.skipped += 1;
                continue;
            };
            if !e.dry_run {
                match &e.outcome {
                    CleanOutcome::Freed { bytes } => out.freed += bytes,
                    CleanOutcome::Partial { freed, .. } => out.freed += freed,
                    CleanOutcome::Recycled { bytes } | CleanOutcome::PartlyRecycled { bytes, .. } => {
                        out.binned += bytes
                    }
                    _ => {}
                }
            }
            if newest.len() == limit {
                newest.pop_front();
                out.truncated = true;
            }
            if limit > 0 {
                newest.push_back(e);
            } else {
                out.truncated = true;
            }
        }
        out.entries = newest.into_iter().rev().collect();
        Ok(out)
    }

    pub fn append_history(&self, entries: &[HistoryEntry]) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.file("history.jsonl"))?;
        for e in entries {
            let mut line = serde_json::to_string(e)?;
            line.push('\n');
            f.write_all(line.as_bytes())?;
        }
        Ok(())
    }
}

fn backup_path(path: &Path) -> PathBuf {
    let mut bak = path.as_os_str().to_owned();
    bak.push(".bak");
    PathBuf::from(bak)
}

/// Missing file -> `Ok(None)`. Unreadable right now (locked, denied) ->
/// `Err`, file untouched. Unusable content (invalid UTF-8, bad JSON) -> the
/// original is preserved as `.bak` and `Ok(None)` returned, so a later save of
/// defaults cannot destroy it.
/// `<settings.json|last-scan.json|schedule.json>.<digits>.<digits>.tmp`,
/// exactly what `save_json` writes for the store's own files.
fn is_our_temp_name(name: &str) -> bool {
    let Some(rest) = name.strip_suffix(".tmp") else { return false };
    ["settings.json.", "last-scan.json.", "schedule.json."].iter().any(|base| {
        rest.strip_prefix(base).is_some_and(|tail| {
            let mut parts = tail.split('.');
            let digits = |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
            digits(parts.next()) && digits(parts.next()) && parts.next().is_none()
        })
    })
}

fn load_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    match serde_json::from_slice(&bytes) {
        Ok(v) => Ok(Some(v)),
        Err(_) => {
            // Write the bytes we already hold, so this works even if the
            // rename would fail; then move the corrupt file out of the way.
            let bak = backup_path(path);
            if fs::write(&bak, &bytes).is_ok() {
                let _ = fs::remove_file(path);
            }
            Ok(None)
        }
    }
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// One rename onto a store file at a time in this process: on Windows two
/// renames onto the same target race (the loser gets "Access is denied" or a
/// sharing violation while the winner's replace is still in flight).
static RENAME_LOCK: Mutex<()> = Mutex::new(());

/// How often, and how long apart, a rename refused for a sharing reason is
/// tried again: another program (a virus scanner, an indexer) may briefly
/// hold the target open.
const RENAME_TRIES: u32 = 20;
const RENAME_PAUSE: Duration = Duration::from_millis(25);

/// The target is briefly held by someone else (Windows error codes 5,
/// access denied, and 32/33, sharing and lock violation).
fn briefly_busy(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

/// Rename `tmp` over `path`, retrying briefly while the target is busy.
/// The lock is held per attempt, never while waiting, so one refused save
/// doesn't stall the others.
fn replace_file(tmp: &Path, path: &Path) -> io::Result<()> {
    let mut tries = 1;
    loop {
        let renamed = {
            let _g = RENAME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            fs::rename(tmp, path)
        };
        match renamed {
            Err(e) if briefly_busy(&e) && tries < RENAME_TRIES => {
                tries += 1;
                std::thread::sleep(RENAME_PAUSE);
            }
            other => return other,
        }
    }
}

/// Write to a uniquely named temp file, sync it, then rename over the target.
fn save_json<T: Serialize>(path: &Path, v: &T) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = PathBuf::from(tmp);
    let res = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(v)?)?;
        f.sync_all()?;
        drop(f);
        replace_file(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(at: i64, outcome: CleanOutcome, dry_run: bool) -> HistoryEntry {
        HistoryEntry { at, path: format!(r"C:\p{at}"), outcome, dry_run, run: Some("r".into()) }
    }

    #[test]
    fn the_update_marker_is_taken_once() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().join("Sweep"));
        assert!(!s.take_update_marker());
        s.set_update_marker().unwrap();
        assert!(s.take_update_marker());
        assert!(!s.take_update_marker(), "the next start is an ordinary one");
    }

    #[test]
    fn history_reads_newest_first_with_totals() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        assert_eq!(s.read_history(10).unwrap().entries.len(), 0); // missing file
        s.append_history(&[
            entry(1, CleanOutcome::Freed { bytes: 5 }, false),
            entry(2, CleanOutcome::Recycled { bytes: 7 }, false),
            entry(3, CleanOutcome::DryRun { bytes: 100, note: None }, true),
            entry(4, CleanOutcome::Partial { freed: 2, reason: "x".into() }, false),
        ])
        .unwrap();
        let h = s.read_history(10).unwrap();
        assert_eq!(h.entries.iter().map(|e| e.at).collect::<Vec<_>>(), vec![4, 3, 2, 1]);
        assert_eq!((h.freed, h.binned, h.skipped, h.truncated), (7, 7, 0, false));
    }

    #[test]
    fn history_skips_bad_lines_and_ignores_a_line_being_written() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        s.append_history(&[entry(1, CleanOutcome::Freed { bytes: 5 }, false)]).unwrap();
        let mut f = OpenOptions::new().append(true).open(t.path().join("history.jsonl")).unwrap();
        f.write_all(b"{oops\n{\"at\":2,\"pa").unwrap();
        let h = s.read_history(10).unwrap();
        assert_eq!((h.entries.len(), h.skipped), (1, 1));
    }

    #[test]
    fn history_lines_from_before_run_ids_still_read() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        fs::write(
            t.path().join("history.jsonl"),
            "{\"at\":9,\"path\":\"C:\\\\x\",\"outcome\":{\"status\":\"freed\",\"bytes\":3},\"dryRun\":false}\n",
        )
        .unwrap();
        let h = s.read_history(10).unwrap();
        assert_eq!(h.entries[0].run, None);
        assert_eq!(h.freed, 3);
    }

    #[test]
    fn history_keeps_only_the_newest_but_totals_all() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        let many: Vec<_> = (1..=5).map(|i| entry(i, CleanOutcome::Freed { bytes: 1 }, false)).collect();
        s.append_history(&many).unwrap();
        let h = s.read_history(2).unwrap();
        assert_eq!(h.entries.iter().map(|e| e.at).collect::<Vec<_>>(), vec![5, 4]);
        assert!(h.truncated);
        assert_eq!(h.freed, 5);
    }

    #[test]
    fn schedule_round_trips_and_defaults_when_missing() {
        use crate::reminder::ScheduleState;
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().join("Sweep"));
        assert_eq!(s.load_schedule().unwrap(), ScheduleState::default());
        let v = ScheduleState { last_scan_at: Some(5), paused_until: Some(9), ..ScheduleState::default() };
        s.save_schedule(&v).unwrap();
        assert_eq!(s.load_schedule().unwrap(), v);
    }

    #[test]
    fn corrupt_schedule_is_backed_up_and_defaults_used() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        fs::write(t.path().join("schedule.json"), "{oops").unwrap();
        assert_eq!(s.load_schedule().unwrap(), crate::reminder::ScheduleState::default());
        assert!(t.path().join("schedule.json.bak").exists());
    }

    #[test]
    fn schedule_temp_files_count_as_ours() {
        assert!(is_our_temp_name("schedule.json.12.3.tmp"));
        assert!(!is_our_temp_name("schedule.json.x.3.tmp"));
    }

    #[test]
    fn autostart_is_on_and_reminders_start_at_20_gb_by_default() {
        let s = Settings::default();
        assert!(s.autostart);
        assert_eq!(s.reminder_gb, 20);
    }

    #[test]
    fn settings_saved_before_step_3_load_with_the_new_defaults() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        fs::write(t.path().join("settings.json"), r#"{"roots":[],"ageDays":7}"#).unwrap();
        let v = s.load_settings().unwrap();
        assert_eq!(v.age_days, 7);
        assert!(v.autostart);
        assert_eq!(v.reminder_gb, 20);
        assert!(!v.recycle, "permanent by default");
    }

    #[test]
    fn a_zero_reminder_threshold_is_raised_to_1_gb() {
        let v = Settings { reminder_gb: 0, ..Settings::default() }.cleaned().unwrap();
        assert_eq!(v.reminder_gb, 1);
    }

    #[test]
    fn new_fields_use_camel_case_on_disk() {
        let json = serde_json::to_string(&Settings::default()).unwrap();
        assert!(json.contains(r#""autostart":true"#), "{json}");
        assert!(json.contains(r#""reminderGb":20"#), "{json}");
    }

    #[test]
    fn settings_round_trip_and_default() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().join("Sweep"));
        assert_eq!(s.load_settings().unwrap().age_days, 30);
        let mut v = s.load_settings().unwrap();
        v.dry_run = true;
        v.path_exclusions = vec![r"C:\keep".into()];
        s.save_settings(&v).unwrap();
        assert_eq!(s.load_settings().unwrap(), v);
    }

    #[test]
    fn corrupt_settings_are_backed_up() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        fs::write(t.path().join("settings.json"), "{not json").unwrap();
        assert_eq!(s.load_settings().unwrap().age_days, 30);
        assert!(t.path().join("settings.json.bak").exists());
    }

    #[test]
    fn invalid_utf8_settings_are_backed_up_not_lost() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        let mut bytes = br#"{"nameExclusions":["#.to_vec();
        bytes.extend_from_slice(&[0xff, 0xfe]);
        bytes.extend_from_slice(br#"]}"#);
        fs::write(t.path().join("settings.json"), &bytes).unwrap();
        assert_eq!(s.load_settings().unwrap().age_days, 30);
        assert_eq!(fs::read(t.path().join("settings.json.bak")).unwrap(), bytes);
    }

    #[test]
    fn unreadable_settings_are_an_error_not_defaults() {
        // A read error (here: a folder in the way; in life, an AV lock) must
        // never be mistaken for "no exclusions".
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        fs::create_dir(t.path().join("settings.json")).unwrap();
        assert!(s.load_settings().is_err());
        assert!(t.path().join("settings.json").is_dir(), "left alone");
    }

    #[test]
    fn missing_settings_are_defaults() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().join("nope"));
        assert_eq!(s.load_settings().unwrap(), Settings::default());
    }

    #[test]
    fn cleaned_settings_trim_and_drop_blanks() {
        let v = Settings {
            roots: vec![r" C:\code ".into(), "".into(), "  ".into()],
            name_exclusions: vec![" keep ".into(), " ".into()],
            path_exclusions: vec![concat!("\t", r"D:\x", "\t").into(), "".into()],
            age_days: 7,
            dry_run: true,
            autostart: false,
            reminder_gb: 5,
            recycle: true,
            auto_update: false,
        }
        .cleaned()
        .unwrap();
        assert_eq!(v.roots, vec![r"C:\code".to_string()]);
        assert_eq!(v.name_exclusions, vec!["keep".to_string()]);
        assert_eq!(v.path_exclusions, vec![r"D:\x".to_string()]);
        assert_eq!((v.age_days, v.dry_run), (7, true));
        assert_eq!((v.autostart, v.reminder_gb), (false, 5));
        assert!(v.recycle);
    }

    #[test]
    fn relative_roots_are_rejected() {
        for bad in ["code", r"\code", "C:code", r"..\x"] {
            let v = Settings { roots: vec![bad.into()], ..Settings::default() };
            assert!(v.cleaned().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn relative_path_exclusions_are_rejected() {
        // `keep` would be judged against the working folder, not where the
        // user meant: refuse it like a relative root.
        for bad in ["keep", r"\keep", "C:keep", r"..\x"] {
            let v = Settings { path_exclusions: vec![bad.into()], ..Settings::default() };
            assert!(v.cleaned().is_err(), "{bad:?}");
        }
        let ok = Settings {
            path_exclusions: vec![r"D:\keep".into(), r"\\srv\share\x".into()],
            ..Settings::default()
        };
        assert!(ok.cleaned().is_ok());
    }

    #[test]
    fn stale_temp_files_are_removed_fresh_and_others_kept() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for name in [
            "settings.json.12.0.tmp",
            "last-scan.json.9.3.tmp",
            "settings.json.123.4.tmp",
        ] {
            let f = fs::File::create(d.join(name)).unwrap();
            f.set_modified(old).unwrap();
        }
        fs::write(d.join("settings.json.1.1.tmp"), "in progress").unwrap(); // fresh
        // Old but not ours: kept.
        for name in ["notes.tmp", "foo.json.old.tmp", "settings.json.x.1.tmp"] {
            let f = fs::File::create(d.join(name)).unwrap();
            f.set_modified(old).unwrap();
        }
        fs::write(d.join("settings.json"), "{}").unwrap();
        Store::new(d.to_path_buf()).remove_stale_temp_files();
        let mut left: Vec<String> = fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            vec!["foo.json.old.tmp", "notes.tmp", "settings.json", "settings.json.1.1.tmp", "settings.json.x.1.tmp"]
        );
        // A missing folder is fine.
        Store::new(d.join("nope")).remove_stale_temp_files();
    }

    #[test]
    fn concurrent_saves_do_not_collide() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().to_path_buf();
        let hs: Vec<_> = (0..8)
            .map(|i| {
                let d = dir.clone();
                std::thread::spawn(move || {
                    let s = Store::new(d);
                    let v = Settings { age_days: i, ..Default::default() };
                    for _ in 0..20 {
                        s.save_settings(&v).unwrap();
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let n = fs::read_dir(&dir).unwrap().count();
        assert_eq!(n, 1, "no stray temp files");
    }

    #[cfg(windows)]
    #[test]
    fn a_save_waits_out_a_brief_lock_on_the_file() {
        // A virus scanner or indexer may hold settings.json open without
        // sharing for a moment: the save waits, it doesn't fail.
        use std::os::windows::fs::OpenOptionsExt;
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        s.save_settings(&Settings::default()).unwrap();
        let held = OpenOptions::new().read(true).share_mode(0).open(t.path().join("settings.json")).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(held);
        });
        let v = Settings { age_days: 7, ..Default::default() };
        let saved = s.save_settings(&v);
        release.join().unwrap();
        saved.unwrap();
        assert_eq!(s.load_settings().unwrap().age_days, 7);
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 1, "no stray temp files");
    }

    #[cfg(windows)]
    #[test]
    fn a_save_onto_a_file_held_for_good_fails_and_leaves_no_temp_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        s.save_settings(&Settings::default()).unwrap();
        let _held = OpenOptions::new().read(true).share_mode(0).open(t.path().join("settings.json")).unwrap();
        assert!(s.save_settings(&Settings { age_days: 7, ..Default::default() }).is_err());
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 1, "no stray temp files");
    }

    #[test]
    fn missing_fields_take_defaults() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        fs::write(t.path().join("settings.json"), r#"{"dryRun":true}"#).unwrap();
        let v = s.load_settings().unwrap();
        assert!(v.dry_run);
        assert_eq!(v.age_days, 30);
    }

    #[test]
    fn last_scan_round_trip() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        assert!(s.load_last_scan().is_none());
        let r = ScanResult {
            scan_id: "x".into(),
            started_at: 1,
            finished_at: Some(2),
            candidates: vec![],
            skipped_dirs: 3,
            cancelled: false,
        };
        s.save_last_scan(&r).unwrap();
        assert_eq!(s.load_last_scan().unwrap().skipped_dirs, 3);
    }

    #[test]
    fn history_appends_lines() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        let e = HistoryEntry {
            at: 1,
            path: "p".into(),
            outcome: CleanOutcome::Freed { bytes: 5 },
            dry_run: false,
            run: None,
        };
        s.append_history(std::slice::from_ref(&e)).unwrap();
        s.append_history(&[e]).unwrap();
        let text = fs::read_to_string(t.path().join("history.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains(r#""status":"freed""#));
    }
}
