//! Small JSON files under `%APPDATA%\Sweep`: settings, last scan, history.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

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
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            roots: std::env::var("USERPROFILE").map(|p| vec![p]).unwrap_or_default(),
            name_exclusions: vec![],
            path_exclusions: vec![],
            age_days: 30,
            dry_run: false,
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
            ..self
        })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub at: i64,
    pub path: String,
    pub outcome: CleanOutcome,
    pub dry_run: bool,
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
/// `<settings.json|last-scan.json>.<digits>.<digits>.tmp`, exactly what
/// `save_json` writes for the store's own files.
fn is_our_temp_name(name: &str) -> bool {
    let Some(rest) = name.strip_suffix(".tmp") else { return false };
    ["settings.json.", "last-scan.json."].iter().any(|base| {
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
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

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
        }
        .cleaned()
        .unwrap();
        assert_eq!(v.roots, vec![r"C:\code".to_string()]);
        assert_eq!(v.name_exclusions, vec!["keep".to_string()]);
        assert_eq!(v.path_exclusions, vec![r"D:\x".to_string()]);
        assert_eq!((v.age_days, v.dry_run), (7, true));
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
                    let mut v = Settings::default();
                    v.age_days = i;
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
        };
        s.append_history(&[e.clone()]).unwrap();
        s.append_history(&[e]).unwrap();
        let text = fs::read_to_string(t.path().join("history.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains(r#""status":"freed""#));
    }
}
