//! Tauri commands for the Clean tab. Scans and cleans run on worker threads and
//! report through events; they are mutually exclusive.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::clean;
use crate::model::{now_secs, Candidate, CleanItemResult, CleanOutcome, ScanResult};
use crate::sources::project::{norm, SkipSet};
use crate::store::{HistoryEntry, Settings, Store};

const SETTINGS_UNREADABLE: &str = "Couldn't read settings, try again";
use crate::sweep::{self, ScanInput, ScanSink};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Busy {
    Idle,
    Scanning,
    Cleaning,
}

pub struct AppState {
    store: Store,
    busy: Mutex<Busy>,
    cancel: Mutex<Arc<AtomicBool>>,
    last: Mutex<Option<ScanResult>>,
}

impl AppState {
    pub fn new(store: Store) -> Self {
        AppState {
            store,
            busy: Mutex::new(Busy::Idle),
            cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
            last: Mutex::new(None),
        }
    }

    fn claim(&self, what: Busy) -> Result<(), String> {
        let mut b = self.busy.lock().unwrap();
        if *b != Busy::Idle {
            return Err("Sweep is busy; wait for the current scan or clean to finish".into());
        }
        *b = what;
        Ok(())
    }
}

/// Sets the state back to Idle when dropped, even on panic.
struct IdleOnDrop(Arc<AppState>);
impl Drop for IdleOnDrop {
    fn drop(&mut self) {
        *self.0.busy.lock().unwrap_or_else(|e| e.into_inner()) = Busy::Idle;
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CandidateFound<'a> {
    scan_id: &'a str,
    candidate: &'a Candidate,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CandidateSized<'a> {
    scan_id: &'a str,
    id: &'a str,
    size: u64,
    note: Option<&'a str>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanDone {
    scan_id: String,
    skipped_dirs: u64,
    cancelled: bool,
}

struct EventSink {
    app: AppHandle,
    scan_id: String,
}

impl ScanSink for EventSink {
    fn found(&self, c: &Candidate) {
        let _ = self.app.emit("candidate-found", CandidateFound { scan_id: &self.scan_id, candidate: c });
    }
    fn sized(&self, id: &str, size: u64, note: Option<&str>) {
        let _ = self
            .app
            .emit("candidate-sized", CandidateSized { scan_id: &self.scan_id, id, size, note });
    }
}

/// Runs `f` on a blocking worker thread: these commands touch the disk
/// (parse, canonicalize, fsync) and must never run on the UI thread.
async fn blocking<T: Send + 'static>(
    st: Arc<AppState>,
    f: impl FnOnce(&AppState) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || f(&st))
        .await
        .map_err(|e| format!("task failed: {e}"))?
}

#[tauri::command]
pub async fn get_settings(state: State<'_, Arc<AppState>>) -> Result<Settings, String> {
    blocking(state.inner().clone(), |st| st.settings()).await
}

#[tauri::command]
pub async fn set_settings(state: State<'_, Arc<AppState>>, settings: Settings) -> Result<(), String> {
    blocking(state.inner().clone(), move |st| {
        let settings = settings.cleaned()?;
        st.store.save_settings(&settings).map_err(|e| e.to_string())
    })
    .await
}

/// Latest results, with the current exclusions applied (so "Never sweep this"
/// sticks across reloads and restarts).
#[tauri::command]
pub async fn get_results(state: State<'_, Arc<AppState>>) -> Result<Option<ScanResult>, String> {
    blocking(state.inner().clone(), |st| st.results()).await
}

impl AppState {
    /// Settings, or a refusal: never defaults standing in for unread exclusions.
    fn settings(&self) -> Result<Settings, String> {
        self.store.load_settings().map_err(|_| SETTINGS_UNREADABLE.to_string())
    }

    /// The stored candidates for `ids` from scan `scan_id`, each once.
    fn select(&self, scan_id: &str, ids: Vec<String>) -> Result<Vec<Candidate>, String> {
        let wanted: HashSet<String> = ids.into_iter().collect();
        let last = self.last.lock().unwrap();
        let r = last.as_ref().ok_or("No scan yet")?;
        if r.scan_id != scan_id {
            return Err("These results are out of date. Rescan first.".into());
        }
        // A scan saved before roots were de-duplicated may list a folder twice.
        let mut taken = HashSet::new();
        let cands: Vec<Candidate> = r
            .candidates
            .iter()
            .filter(|c| wanted.contains(&c.id) && taken.insert(c.id.as_str()))
            .cloned()
            .collect();
        if cands.len() != wanted.len() {
            return Err("Some items are not in the current scan. Rescan first.".into());
        }
        Ok(cands)
    }

    fn results(&self) -> Result<Option<ScanResult>, String> {
        let mut r = {
            let mut last = self.last.lock().unwrap();
            if last.is_none() {
                *last = self.store.load_last_scan();
            }
            match last.clone() {
                Some(r) => r,
                None => return Ok(None),
            }
        };
        // A scan saved before roots were de-duplicated may list a folder twice.
        let mut ids = HashSet::new();
        r.candidates.retain(|c| ids.insert(c.id.clone()));
        // Without the exclusions, excluded rows would show as eligible.
        let settings = self.settings()?;
        let skip = SkipSet::new(
            settings.path_exclusions.iter().map(PathBuf::from),
            &settings.name_exclusions,
            None,
        );
        for c in r.candidates.iter_mut() {
            let path = norm(&PathBuf::from(&c.path));
            if c.eligible && (skip.skips_path(&path) || skip.skips_name(&c.folder)) {
                c.eligible = false;
                c.pre_ticked = false;
                c.tick_reason = None;
                c.reason = Some("Excluded by you".into());
            }
        }
        Ok(Some(r))
    }
}

/// Start a scan with a caller-chosen id (so the UI can match events that
/// arrive before this call returns).
#[tauri::command]
pub fn scan_start(app: AppHandle, state: State<'_, Arc<AppState>>, scan_id: String) -> Result<(), String> {
    state.claim(Busy::Scanning)?;
    let st: Arc<AppState> = state.inner().clone();
    let idle = IdleOnDrop(st.clone());
    let cancel = Arc::new(AtomicBool::new(false));
    *st.cancel.lock().unwrap() = cancel.clone();
    let settings = st.settings()?;
    std::thread::spawn(move || {
        let input = ScanInput {
            scan_id: scan_id.clone(),
            roots: settings.roots.iter().map(PathBuf::from).collect(),
            skip: SkipSet::standard(&settings.path_exclusions, &settings.name_exclusions),
            age_days: settings.age_days,
            now: now_secs(),
        };
        let sink = EventSink { app: app.clone(), scan_id: scan_id.clone() };
        let result = sweep::run_scan(&input, &cancel, &sink);
        if !result.cancelled {
            let _ = st.store.save_last_scan(&result);
        }
        let done = ScanDone {
            scan_id,
            skipped_dirs: result.skipped_dirs,
            cancelled: result.cancelled,
        };
        *st.last.lock().unwrap() = Some(result);
        drop(idle);
        let _ = app.emit("scan-done", done);
    });
    Ok(())
}

#[tauri::command]
pub fn scan_cancel(state: State<'_, Arc<AppState>>) {
    state.cancel.lock().unwrap().store(true, Ordering::Relaxed);
}

/// Clean items of the last scan, by id. Paths are never taken from the
/// caller: every item comes from the backend's own copy of that scan.
#[tauri::command]
pub async fn clean(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    scan_id: String,
    ids: Vec<String>,
    dry_run: bool,
) -> Result<Vec<CleanItemResult>, String> {
    let st: Arc<AppState> = state.inner().clone();
    // Claim before reading the results, so no scan can replace them between
    // the check below and the clean.
    st.claim(Busy::Cleaning)?;
    let idle = IdleOnDrop(st.clone());
    let cands = st.select(&scan_id, ids)?;
    let settings = st.settings()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _idle = idle;
        // The mode the user confirmed, or dry run if settings say so: a
        // mismatch can only make the clean safer.
        let dry = dry_run || settings.dry_run;
        let skip = SkipSet::standard(&settings.path_exclusions, &settings.name_exclusions);
        // History is written per item as it finishes, so a crash mid-clean
        // still records the deletes that already happened. The lock keeps
        // lines from the 4 workers whole.
        let history_lock = Mutex::new(());
        let results = clean::run_clean(&cands, &skip, dry, &|r| {
            {
                let _g = history_lock.lock().unwrap_or_else(|e| e.into_inner());
                let _ = st.store.append_history(&[HistoryEntry {
                    at: now_secs(),
                    path: r.id.clone(),
                    outcome: r.outcome.clone(),
                    dry_run: dry,
                }]);
            }
            let _ = app.emit("clean-progress", r);
        });

        // Drop freed items from the stored results; shrink partial ones.
        // Saved after the lock is released: the save syncs to disk.
        let snapshot = {
            let mut last = st.last.lock().unwrap();
            last.as_mut().map(|scan| {
                for r in &results {
                    match &r.outcome {
                        CleanOutcome::Freed { .. } => scan.candidates.retain(|c| c.id != r.id),
                        CleanOutcome::Partial { freed, .. } => {
                            if let Some(c) = scan.candidates.iter_mut().find(|c| c.id == r.id) {
                                c.size = c.size.map(|s| s.saturating_sub(*freed));
                            }
                        }
                        _ => {}
                    }
                }
                scan.clone()
            })
        };
        if let Some(scan) = snapshot {
            let _ = st.store.save_last_scan(&scan);
        }
        results
    })
    .await
    .map_err(|e| format!("clean task failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CleanOutcome;
    use crate::testutil::{tmp, write};

    fn state_with(r: ScanResult) -> (tempfile::TempDir, AppState) {
        let t = tempfile::tempdir().unwrap();
        let st = AppState::new(Store::new(t.path().to_path_buf()));
        *st.last.lock().unwrap() = Some(r);
        (t, st)
    }

    fn scan(roots: Vec<PathBuf>) -> ScanResult {
        let input = ScanInput {
            scan_id: "s1".into(),
            roots,
            skip: SkipSet::new(Vec::<PathBuf>::new(), &[], None),
            age_days: 30,
            now: now_secs(),
        };
        struct NoSink;
        impl ScanSink for NoSink {
            fn found(&self, _: &Candidate) {}
            fn sized(&self, _: &str, _: u64, _: Option<&str>) {}
        }
        sweep::run_scan(&input, &AtomicBool::new(false), &NoSink)
    }

    #[test]
    fn nested_roots_candidate_can_be_cleaned() {
        let (_t, root) = tmp();
        write(&root.join("a/b/p/package.json"), 2);
        write(&root.join("a/b/p/node_modules/x.bin"), 10);
        let r = scan(vec![root.join("a"), root.join("a/b")]);
        assert_eq!(r.candidates.len(), 1);
        let id = r.candidates[0].id.clone();
        let (_s, st) = state_with(r);
        let cands = st.select("s1", vec![id.clone()]).unwrap();
        assert_eq!(cands.len(), 1);
        let skip = SkipSet::new(Vec::<PathBuf>::new(), &[], None);
        let out = clean::run_clean(&cands, &skip, true, &|_| {});
        assert!(matches!(out[0].outcome, CleanOutcome::DryRun { .. }), "{:?}", out[0].outcome);
    }

    #[test]
    fn duplicate_stored_candidates_are_selected_once() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/x.bin"), 10);
        let mut r = scan(vec![root.clone()]);
        let dup = r.candidates[0].clone();
        r.candidates.push(dup);
        let id = r.candidates[0].id.clone();
        let (_s, st) = state_with(r);
        let cands = st.select("s1", vec![id.clone(), id]).unwrap();
        assert_eq!(cands.len(), 1);
    }

    #[test]
    fn unknown_id_or_stale_scan_is_refused() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        assert!(st.select("s1", vec!["nope".into()]).is_err());
        assert!(st.select("old", vec![]).is_err());
    }
}
