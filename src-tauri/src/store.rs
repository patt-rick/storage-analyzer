//! Small JSON files under `%APPDATA%\Sweep`: settings, last scan, history.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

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
            writeln!(f, "{}", serde_json::to_string(e)?)?;
        }
        Ok(())
    }
}

/// Missing file -> None. Unparseable file -> renamed to `.bak`, None.
fn load_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(v) => Some(v),
        Err(_) => {
            let mut bak = path.as_os_str().to_owned();
            bak.push(".bak");
            let _ = fs::rename(path, PathBuf::from(bak));
            None
        }
    }
}

/// Write to a temp file, then rename over the target.
fn save_json<T: Serialize>(path: &Path, v: &T) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
    fs::rename(&tmp, path)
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
