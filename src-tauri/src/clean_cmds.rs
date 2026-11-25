//! Tauri commands for the Clean tab. Scans and cleans run on worker threads and
//! report through events; they are mutually exclusive.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::clean;
use crate::model::{now_secs, Candidate, CleanItemResult, CleanOutcome, ScanResult};
use crate::git::GitCache;
use crate::sources::{self, Sources};
use crate::store::{HistoryEntry, Settings, Store};

use crate::sweep::{self, ScanInput, ScanSink};

const SETTINGS_UNREADABLE: &str = "Couldn't read settings, try again";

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
    /// Set by "Stop": the running clean starts no further item.
    clean_stop: Arc<AtomicBool>,
    /// Set by "Stop after current items and close": close once the clean
    /// has ended.
    close_when_idle: AtomicBool,
    /// The running scan's id (meaningful while `Scanning`).
    scan_id: Mutex<Option<String>>,
    /// `(done, total)` items of the running clean.
    clean_progress: Mutex<(usize, usize)>,
    last: Mutex<Option<ScanResult>>,
}

impl AppState {
    pub fn new(store: Store) -> Self {
        AppState {
            store,
            busy: Mutex::new(Busy::Idle),
            cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
            clean_stop: Arc::new(AtomicBool::new(false)),
            close_when_idle: AtomicBool::new(false),
            scan_id: Mutex::new(None),
            clean_progress: Mutex::new((0, 0)),
            last: Mutex::new(None),
        }
    }

    /// Set the state to `what` if Idle. The lock is returned held, so the
    /// caller can set what goes with the new state before anyone reads it.
    fn claim(&self, what: Busy) -> Result<std::sync::MutexGuard<'_, Busy>, String> {
        let mut b = self.busy.lock().unwrap();
        if *b != Busy::Idle {
            return Err("Sweep is busy; wait for the current scan or clean to finish".into());
        }
        *b = what;
        Ok(b)
    }

    /// Closing the window mid-clean would end the app mid-delete; a scan
    /// can be interrupted freely.
    pub fn blocks_close(&self) -> bool {
        *self.busy.lock().unwrap_or_else(|e| e.into_inner()) == Busy::Cleaning
    }

    /// Stop the running clean after the items already started; with `close`,
    /// also ask for the window to close once it has ended. `true` when
    /// nothing blocks closing now (the caller closes right away).
    ///
    /// The flag is set before the busy state is read, and a clean sets Idle
    /// before reading the flag (`close_after_clean`): whichever runs second
    /// sees the other, so a close asked for as the clean ends is never lost.
    fn request_stop(&self, close: bool) -> bool {
        if close {
            self.close_when_idle.store(true, Ordering::SeqCst);
        }
        let b = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        if *b == Busy::Cleaning {
            self.clean_stop.store(true, Ordering::SeqCst);
        }
        // Closing now: the request is used up (a later clean mustn't close).
        if close && *b != Busy::Cleaning {
            self.close_when_idle.store(false, Ordering::SeqCst);
            return true;
        }
        false
    }

    /// After a clean has ended (Idle already set): should the window close?
    /// Takes the request, so it closes once.
    fn close_after_clean(&self) -> bool {
        self.close_when_idle.swap(false, Ordering::SeqCst)
    }

    /// `claim(Scanning)`, recording `id` as the running scan under the same
    /// lock, so `status` never pairs "scanning" with another scan's id.
    fn claim_scan(&self, id: &str) -> Result<(), String> {
        let _b = self.claim(Busy::Scanning)?;
        *self.scan_id.lock().unwrap() = Some(id.to_string());
        Ok(())
    }

    /// `claim(Cleaning)`, clearing an earlier clean's stop flag and progress
    /// under the same lock: a stop pressed as this clean starts sticks, and
    /// `status` never shows the old counts.
    fn claim_clean(&self) -> Result<(), String> {
        let _b = self.claim(Busy::Cleaning)?;
        self.clean_stop.store(false, Ordering::SeqCst);
        *self.clean_progress.lock().unwrap_or_else(|e| e.into_inner()) = (0, 0);
        Ok(())
    }

    /// A clean of `total` items has started.
    fn clean_started(&self, total: usize) {
        *self.clean_progress.lock().unwrap_or_else(|e| e.into_inner()) = (0, total);
    }

    /// One more item of the running clean has an outcome.
    fn clean_item_done(&self) {
        self.clean_progress.lock().unwrap_or_else(|e| e.into_inner()).0 += 1;
    }

    /// What is running now, for a UI that (re)loads mid-scan or mid-clean.
    fn status(&self) -> Status {
        let b = *self.busy.lock().unwrap_or_else(|e| e.into_inner());
        let (clean_done, clean_total) = match b {
            Busy::Cleaning => *self.clean_progress.lock().unwrap_or_else(|e| e.into_inner()),
            _ => (0, 0),
        };
        let scan_id = match b {
            Busy::Scanning => self.scan_id.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            _ => None,
        };
        let busy = match b {
            Busy::Idle => "idle",
            Busy::Scanning => "scanning",
            Busy::Cleaning => "cleaning",
        };
        Status { busy, scan_id, clean_done, clean_total }
    }

    /// The sources, built from the settings as stored right now; unreadable
    /// settings are an error. `git` is shared by every item of one clean.
    fn sources_now(&self, git: &Arc<GitCache>) -> Result<Sources, String> {
        let s = self.settings()?;
        Ok(sources::standard(&s, git.clone()))
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    busy: &'static str,
    scan_id: Option<String>,
    clean_done: usize,
    clean_total: usize,
}

/// Emits `scan-done` when dropped: the real outcome once the scan has
/// finished, or `cancelled: true` if the scan thread panicked, so the UI never
/// waits forever.
struct ScanDoneOnDrop {
    app: AppHandle,
    done: ScanDone,
}
impl Drop for ScanDoneOnDrop {
    fn drop(&mut self) {
        let _ = self.app.emit("scan-done", self.done.clone());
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

/// What a clean returns: each item's outcome, plus notes the user should
/// see that didn't stop the clean (e.g. the history couldn't be written).
#[derive(Serialize)]
pub struct CleanResponse {
    results: Vec<CleanItemResult>,
    notes: Vec<String>,
}

/// The clean history, written per item as it finishes, so a crash mid-clean
/// still records the deletes that already happened. A failed write never
/// fails the clean; the first one per clean is returned as a note for the UI.
struct HistoryLog<'a> {
    store: &'a Store,
    /// Keeps lines from the 4 workers whole.
    lock: Mutex<()>,
    warned: AtomicBool,
}

impl<'a> HistoryLog<'a> {
    fn new(store: &'a Store) -> Self {
        HistoryLog { store, lock: Mutex::new(()), warned: AtomicBool::new(false) }
    }

    fn record(&self, path: &str, r: &CleanItemResult, dry_run: bool) -> Option<String> {
        let written = {
            let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            self.store.append_history(&[HistoryEntry {
                at: now_secs(),
                path: path.to_string(),
                outcome: r.outcome.clone(),
                dry_run,
            }])
        };
        match written {
            Ok(()) => None,
            Err(_) if self.warned.swap(true, Ordering::SeqCst) => None,
            Err(e) => Some(format!("Couldn't write the clean history: {e}")),
        }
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
        st.store.save_settings(&settings).map_err(|e| e.to_string())?;
        crate::autostart::apply(settings.autostart)
            .map_err(|e| format!("Settings saved, but starting with Windows couldn't be changed: {e}"))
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
        // The clean refuses these too; refuse the whole request up front.
        if let Some(c) = cands.iter().find(|c| !c.eligible) {
            return Err(format!(
                "{} can't be cleaned: {}",
                c.path,
                c.reason.as_deref().unwrap_or("not eligible")
            ));
        }
        Ok(cands)
    }

    fn results(&self) -> Result<Option<ScanResult>, String> {
        // last-scan.json is parsed under the `last` lock on purpose: concurrent
        // callers wait for one load instead of each parsing it (no double load).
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
        // Without the exclusions, excluded rows would show as eligible. Each
        // source judges its own rows with the same rules its clean re-checks.
        let settings = self.settings()?;
        let srcs = sources::standard(&settings, Arc::default());
        for c in r.candidates.iter_mut() {
            if !c.eligible {
                continue;
            }
            // A kind no source owns can't be checked: refused.
            let excluded = sources::source_for(&srcs, c.kind).is_none_or(|s| s.excluded_now(c));
            if excluded {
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
#[tauri::command(async)]
pub fn scan_start(app: AppHandle, state: State<'_, Arc<AppState>>, scan_id: String) -> Result<(), String> {
    state.claim_scan(&scan_id)?;
    let st: Arc<AppState> = state.inner().clone();
    let idle = IdleOnDrop(st.clone());
    let cancel = Arc::new(AtomicBool::new(false));
    *st.cancel.lock().unwrap() = cancel.clone();
    let settings = st.settings()?;
    std::thread::spawn(move || {
        let mut done = ScanDoneOnDrop {
            app: app.clone(),
            done: ScanDone { scan_id: scan_id.clone(), skipped_dirs: 0, cancelled: true },
        };
        // Declared after `done`, so dropped first: Idle before `scan-done`,
        // on panic too.
        let idle = idle;
        let input = ScanInput {
            scan_id: scan_id.clone(),
            now: now_secs(),
            age_days: settings.age_days,
            sources: sources::standard(&settings, Arc::default()),
        };
        let sink = EventSink { app: app.clone(), scan_id: scan_id.clone() };
        let result = sweep::run_scan(&input, &cancel, &sink);
        if !result.cancelled {
            let _ = st.store.save_last_scan(&result);
        }
        done.done = ScanDone {
            scan_id,
            skipped_dirs: result.skipped_dirs,
            cancelled: result.cancelled,
        };
        *st.last.lock().unwrap() = Some(result);
        drop(idle);
        drop(done);
    });
    Ok(())
}

#[tauri::command]
pub fn scan_cancel(state: State<'_, Arc<AppState>>) {
    state.cancel.lock().unwrap().store(true, Ordering::Relaxed);
}

/// What a history line records for an item: its folder's path (a cache's id
/// is `cache:<name>`, not a path).
fn history_path(cands: &[Candidate], id: &str) -> String {
    cands
        .iter()
        .find(|c| c.id == id)
        .map_or_else(|| id.to_string(), |c| c.path.clone())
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
) -> Result<CleanResponse, String> {
    let st: Arc<AppState> = state.inner().clone();
    // Claim before reading the results, so no scan can replace them between
    // the check below and the clean.
    st.claim_clean()?;
    let idle = IdleOnDrop(st.clone());
    let cands = st.select(&scan_id, ids)?;
    let settings = st.settings()?;
    st.clean_started(cands.len());
    let stop = st.clean_stop.clone();
    let after = (st.clone(), app.clone());
    let out = tauri::async_runtime::spawn_blocking(move || {
        let _idle = idle;
        // The mode the user confirmed, or dry run if settings say so: a
        // mismatch can only make the clean safer.
        let dry = dry_run || settings.dry_run;
        // Exclusions are read again per item: one added mid-clean counts.
        let history = HistoryLog::new(&st.store);
        // Returned with the results, not sent as events: an event could
        // arrive after the reply and never be shown.
        let notes = Mutex::new(Vec::new());
        let results = clean::run_clean(&cands, &|git: &Arc<GitCache>| st.sources_now(git), &stop, dry, &|r| {
            if let Some(note) = history.record(&history_path(&cands, &r.id), r, dry) {
                notes.lock().unwrap_or_else(|e| e.into_inner()).push(note);
            }
            st.clean_item_done();
            let _ = app.emit("clean-progress", r);
        });

        // Drop freed items from the stored results; shrink partial ones.
        // Saved after the lock is released: the save syncs to disk.
        // A dry run changes nothing on disk, so nothing to update.
        let snapshot = if dry {
            None
        } else {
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
        // A cancelled scan was never saved; don't save it now either.
        if let Some(scan) = snapshot.filter(|s| !s.cancelled) {
            let _ = st.store.save_last_scan(&scan);
        }
        let notes = notes.into_inner().unwrap_or_else(|e| e.into_inner());
        CleanResponse { results, notes }
    })
    .await
    .map_err(|e| format!("clean task failed: {e}"));
    // Idle is set by now (`_idle` dropped with the task, panic or not). A
    // reloaded UI showing this clean learns here that it ended.
    let _ = after.1.emit("clean-done", ());
    if after.0.close_after_clean() {
        close_windows(&after.1);
    }
    out
}

/// Close every window (each close request passes: nothing is cleaning).
fn close_windows(app: &AppHandle) {
    for w in app.webview_windows().into_values() {
        let _ = w.close();
    }
}

/// What is running now: a UI reloaded mid-scan attaches to the running
/// scan's events instead of starting one; mid-clean it shows the clean.
#[tauri::command]
pub fn scan_status(state: State<'_, Arc<AppState>>) -> Status {
    state.status()
}

/// Stop the running clean after the items already started ("Stopped by
/// you" for the rest). With `close`, the window closes once it has ended.
#[tauri::command]
pub fn clean_cancel(app: AppHandle, state: State<'_, Arc<AppState>>, close: bool) {
    if state.request_stop(close) {
        close_windows(&app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CleanOutcome;
    use crate::sources::project::SkipSet;
    use crate::sources::projects_only;
    use crate::testutil::{tmp, write};
    use std::path::PathBuf;

    fn state_with(r: ScanResult) -> (tempfile::TempDir, AppState) {
        let t = tempfile::tempdir().unwrap();
        let st = AppState::new(Store::new(t.path().to_path_buf()));
        *st.last.lock().unwrap() = Some(r);
        (t, st)
    }

    fn scan(roots: Vec<PathBuf>) -> ScanResult {
        let input = ScanInput {
            scan_id: "s1".into(),
            now: now_secs(),
            age_days: 30,
            sources: projects_only(roots, SkipSet::new(Vec::<PathBuf>::new(), &[], None)),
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
        let srcs = |_: &Arc<GitCache>| -> Result<Sources, String> {
            Ok(projects_only(vec![], SkipSet::new(Vec::<PathBuf>::new(), &[], None)))
        };
        let out = clean::run_clean(&cands, &srcs, &AtomicBool::new(false), true, &|_| {});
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
    fn ineligible_ids_are_refused() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/x.bin"), 10);
        let mut r = scan(vec![root.clone()]);
        r.candidates[0].eligible = false;
        r.candidates[0].reason = Some("Contains a git repository".into());
        let id = r.candidates[0].id.clone();
        let (_s, st) = state_with(r);
        let e = st.select("s1", vec![id]).unwrap_err();
        assert!(e.contains("can't be cleaned"), "{e}");
    }

    #[test]
    fn results_apply_name_exclusions_on_any_parent() {
        let (_t, root) = tmp();
        write(&root.join("keepme/p/package.json"), 2);
        write(&root.join("keepme/p/node_modules/x.bin"), 10);
        write(&root.join("other/package.json"), 2);
        write(&root.join("other/node_modules/x.bin"), 10);
        let r = scan(vec![root.clone()]);
        assert_eq!(r.candidates.len(), 2);
        let (_s, st) = state_with(r);
        let settings = Settings {
            name_exclusions: vec![" keepme ".into(), "   ".into()],
            ..Settings::default()
        };
        st.store.save_settings(&settings).unwrap();
        let out = st.results().unwrap().unwrap();
        for c in &out.candidates {
            let excluded = c.path.contains("keepme");
            assert_eq!(c.eligible, !excluded, "{}", c.path);
            if excluded {
                assert_eq!(c.reason.as_deref(), Some("Excluded by you"));
                assert!(!c.pre_ticked);
            }
        }
    }

    #[test]
    fn item_exclusions_are_read_from_the_store_each_time() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/x.bin"), 10);
        let r = scan(vec![root.clone()]);
        let c = r.candidates[0].clone();
        let (s, st) = state_with(r);
        let git = Arc::new(GitCache::default());
        let excluded = |st: &AppState| {
            let srcs = st.sources_now(&git).unwrap();
            sources::source_for(&srcs, c.kind).unwrap().excluded_now(&c)
        };
        assert!(!excluded(&st));
        let settings =
            Settings { path_exclusions: vec![root.to_string_lossy().into_owned()], ..Settings::default() };
        st.store.save_settings(&settings).unwrap();
        assert!(excluded(&st));
        // Unreadable settings: an error, never "no exclusions".
        std::fs::remove_file(s.path().join("settings.json")).unwrap();
        std::fs::create_dir(s.path().join("settings.json")).unwrap();
        assert!(st.sources_now(&git).is_err());
    }

    #[test]
    fn closing_is_blocked_only_while_cleaning() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        assert!(!st.blocks_close());
        drop(st.claim(Busy::Scanning).unwrap());
        assert!(!st.blocks_close(), "a scan can be interrupted");
        *st.busy.lock().unwrap() = Busy::Idle;
        drop(st.claim(Busy::Cleaning).unwrap());
        assert!(st.blocks_close());
    }

    #[test]
    fn stop_sets_the_clean_flag_only_while_cleaning() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        // Idle: nothing to stop; closing can happen at once.
        assert!(!st.request_stop(false));
        assert!(!st.clean_stop.load(Ordering::SeqCst));
        drop(st.claim(Busy::Cleaning).unwrap());
        assert!(!st.request_stop(false), "mid-clean: no close now");
        assert!(st.clean_stop.load(Ordering::SeqCst));
        assert!(!st.close_after_clean(), "stop alone never closes");
        assert!(!st.request_stop(true), "mid-clean: the close waits");
        assert!(st.close_after_clean(), "the close happens when the clean ends");
    }

    #[test]
    fn close_asked_when_idle_happens_at_once() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        assert!(st.request_stop(true));
    }

    #[test]
    fn status_names_the_running_scan_and_clean_progress() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        let s = st.status();
        assert_eq!((s.busy, s.scan_id), ("idle", None));
        st.claim_scan("abc").unwrap();
        let s = st.status();
        assert_eq!((s.busy, s.scan_id.as_deref()), ("scanning", Some("abc")));
        assert!(st.claim_scan("other").is_err());
        assert_eq!(st.status().scan_id.as_deref(), Some("abc"), "a refused scan keeps the running id");
        *st.busy.lock().unwrap() = Busy::Idle;
        assert_eq!(st.status().scan_id, None, "no scan running: no id");
        drop(st.claim(Busy::Cleaning).unwrap());
        st.clean_started(3);
        st.clean_item_done();
        let s = st.status();
        assert_eq!((s.busy, s.scan_id, s.clean_done, s.clean_total), ("cleaning", None, 1, 3));
    }

    #[test]
    fn a_new_clean_starts_with_no_stop_and_no_progress() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        drop(st.claim(Busy::Cleaning).unwrap());
        st.clean_started(3);
        st.clean_item_done();
        st.request_stop(false);
        *st.busy.lock().unwrap() = Busy::Idle;
        st.claim_clean().unwrap();
        assert!(!st.clean_stop.load(Ordering::SeqCst), "an old stop carried over");
        let s = st.status();
        assert_eq!((s.clean_done, s.clean_total), (0, 0), "an old clean's progress shown");
        // A stop right after the claim sticks: nothing resets it later.
        st.request_stop(false);
        assert!(st.clean_stop.load(Ordering::SeqCst));
        assert!(st.claim_clean().is_err());
    }

    #[test]
    fn a_close_request_is_used_once() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        drop(st.claim(Busy::Cleaning).unwrap());
        assert!(!st.request_stop(true));
        *st.busy.lock().unwrap() = Busy::Idle;
        assert!(st.close_after_clean());
        assert!(!st.close_after_clean(), "a later clean must not close the window");
        assert!(st.request_stop(true), "idle: close at once");
        assert!(!st.close_after_clean(), "the immediate close used the request");
    }

    #[test]
    fn a_failed_history_write_is_reported_once() {
        let t = tempfile::tempdir().unwrap();
        // A file where the store's folder should be: every write fails.
        let blocked = t.path().join("Sweep");
        std::fs::write(&blocked, "x").unwrap();
        let store = Store::new(blocked);
        let log = HistoryLog::new(&store);
        let r = CleanItemResult { id: "p".into(), outcome: CleanOutcome::Freed { bytes: 1 } };
        let first = log.record("p", &r, false);
        assert!(first.as_deref().is_some_and(|m| m.contains("history")), "{first:?}");
        assert_eq!(log.record("p", &r, false), None, "reported once per clean");

        let ok = Store::new(t.path().join("ok"));
        assert_eq!(HistoryLog::new(&ok).record("p", &r, false), None);
        assert!(t.path().join("ok/history.jsonl").exists());
    }

    #[test]
    fn unknown_id_or_stale_scan_is_refused() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        assert!(st.select("s1", vec!["nope".into()]).is_err());
        assert!(st.select("old", vec![]).is_err());
    }

    fn npm_cache_row(path: &str) -> Candidate {
        Candidate {
            id: "cache:npm".into(),
            kind: crate::model::CandidateKind::Cache,
            path: path.into(),
            folder: "npm cache".into(),
            project: "Global caches".into(),
            size: Some(10),
            badge: crate::git::GitBadge::NotApplicable,
            last_touched: None,
            eligible: true,
            reason: None,
            note: None,
            pre_ticked: false,
            tick_reason: None,
            canonical: path.into(),
        }
    }

    #[test]
    fn results_keep_cache_rows_unless_the_user_excluded_them() {
        // The real npm-cache location sits in AppData, protected for project
        // folders: that protection must not mark cache rows "Excluded by you".
        let local = std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA set");
        let path = format!(r"{local}\npm-cache");
        let r = ScanResult {
            scan_id: "s1".into(),
            started_at: 0,
            finished_at: Some(1),
            candidates: vec![npm_cache_row(&path)],
            skipped_dirs: 0,
            cancelled: false,
        };
        let (_s, st) = state_with(r);
        st.store.save_settings(&Settings::default()).unwrap();
        assert!(st.results().unwrap().unwrap().candidates[0].eligible);
        let excluded = Settings { path_exclusions: vec![path.clone()], ..Settings::default() };
        st.store.save_settings(&excluded).unwrap();
        let c = &st.results().unwrap().unwrap().candidates[0];
        assert!(!c.eligible);
        assert_eq!(c.reason.as_deref(), Some("Excluded by you"));
    }

    #[test]
    fn history_records_the_folder_path_not_the_id() {
        let c = npm_cache_row(r"C:\L\npm-cache");
        assert_eq!(history_path(&[c], "cache:npm"), r"C:\L\npm-cache");
        assert_eq!(history_path(&[], "x"), "x");
    }
}
