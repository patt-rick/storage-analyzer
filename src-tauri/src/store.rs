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

    pub fn load_settings(&self) -> Settings {
        load_json(&self.file("settings.json")).unwrap_or_default()
    }

    pub fn save_settings(&self, s: &Settings) -> io::Result<()> {
        save_json(&self.file("settings.json"), s)
    }

    pub fn load_last_scan(&self) -> Option<ScanResult> {
        load_json(&self.file("last-scan.json"))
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

/// Missing file -> None. Anything else that stops us using the file (read
/// error, invalid UTF-8, bad JSON) -> the original is preserved as `.bak`
/// before None is returned, so a later save of defaults cannot destroy it.
fn load_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => {
            // Locked / unreadable right now: keep a copy if we can.
            let _ = fs::copy(path, backup_path(path));
            return None;
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(v) => Some(v),
        Err(_) => {
            // Write the bytes we already hold, so this works even if the
            // rename would fail; then move the corrupt file out of the way.
            let bak = backup_path(path);
            if fs::write(&bak, &bytes).is_ok() {
                let _ = fs::remove_file(path);
            }
            None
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
        assert_eq!(s.load_settings().age_days, 30);
        let mut v = s.load_settings();
        v.dry_run = true;
        v.path_exclusions = vec![r"C:\keep".into()];
        s.save_settings(&v).unwrap();
        assert_eq!(s.load_settings(), v);
    }

    #[test]
    fn corrupt_settings_are_backed_up() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        fs::write(t.path().join("settings.json"), "{not json").unwrap();
        assert_eq!(s.load_settings().age_days, 30);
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
        assert_eq!(s.load_settings().age_days, 30);
        assert_eq!(fs::read(t.path().join("settings.json.bak")).unwrap(), bytes);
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
        let v = s.load_settings();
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
