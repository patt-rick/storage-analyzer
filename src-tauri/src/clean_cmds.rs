//! Tauri commands for the Clean tab. Scans and cleans run on worker threads and
//! report through events; they are mutually exclusive.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::clean;
use crate::delete;
use crate::reminder::{self, ScheduleState};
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
    /// An update is downloading and installing (the installer ends the
    /// process): no scan or clean may start, so none is cut off half-way.
    Updating,
}

pub struct AppState {
    store: Store,
    busy: Mutex<Busy>,
    cancel: Mutex<Arc<AtomicBool>>,
    /// Set by "Stop": the running clean starts no further item.
    clean_stop: Arc<AtomicBool>,
    /// Set by Quit during a clean: quit once the clean has ended.
    quit_when_idle: AtomicBool,
    /// Quit was chosen: no scan or clean may start any more.
    quitting: AtomicBool,
    /// Held for each load–change–save of `schedule.json`.
    schedule_lock: Mutex<()>,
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
            quit_when_idle: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            schedule_lock: Mutex::new(()),
            scan_id: Mutex::new(None),
            clean_progress: Mutex::new((0, 0)),
            last: Mutex::new(None),
        }
    }

    /// Set the state to `what` if Idle. The lock is returned held, so the
    /// caller can set what goes with the new state before anyone reads it.
    /// Nothing starts once Quit was chosen (`quitting` is set under this lock).
    fn claim(&self, what: Busy) -> Result<std::sync::MutexGuard<'_, Busy>, String> {
        let mut b = self.busy.lock().unwrap();
        if self.quitting.load(Ordering::SeqCst) {
            return Err("Sweep is quitting".into());
        }
        if *b != Busy::Idle {
            return Err("Sweep is busy; wait for the current scan or clean to finish".into());
        }
        *b = what;
        Ok(b)
    }

    /// Ending the process mid-clean would stop a delete half-way; a scan
    /// can be interrupted freely. Closing the window never ends the process.
    pub fn blocks_exit(&self) -> bool {
        *self.busy.lock().unwrap_or_else(|e| e.into_inner()) == Busy::Cleaning
    }

    /// Stop the running clean after the items already started; with `quit`,
    /// also quit Sweep once it has ended, and refuse any new scan or clean
    /// from now on. `true` when nothing blocks quitting now (the caller
    /// exits right away).
    ///
    /// The flag is set before the busy state is read, and a clean sets Idle
    /// before reading the flag (`quit_after_clean`): whichever runs second
    /// sees the other, so a quit asked for as the clean ends is never lost.
    fn request_stop(&self, quit: bool) -> bool {
        if quit {
            self.quit_when_idle.store(true, Ordering::SeqCst);
        }
        let b = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        if quit {
            // Under the busy lock: no claim can slip in after this.
            self.quitting.store(true, Ordering::SeqCst);
        }
        if *b == Busy::Cleaning {
            self.clean_stop.store(true, Ordering::SeqCst);
        }
        // Quitting now: the request is used up.
        if quit && *b != Busy::Cleaning {
            self.quit_when_idle.store(false, Ordering::SeqCst);
            return true;
        }
        false
    }

    /// After a clean has ended (Idle already set): should Sweep quit?
    /// Takes the request, so it quits once.
    fn quit_after_clean(&self) -> bool {
        self.quit_when_idle.swap(false, Ordering::SeqCst)
    }

    /// Quit from the tray (Decision 6): a running scan is cancelled; a
    /// running clean stops after the items already started and Sweep quits
    /// when it ends. `true`: quit now.
    pub fn request_quit(&self) -> bool {
        self.cancel_scan();
        self.request_stop(true)
    }

    /// May the process exit now (`RunEvent::ExitRequested`)? `code` is
    /// `None` when the last window closed: never, Sweep stays in the tray.
    /// With a code (Quit): never mid-clean (Decision 6).
    pub fn exit_allowed(&self, code: Option<i32>) -> bool {
        code.is_some() && !self.blocks_exit()
    }

    pub fn cancel_scan(&self) {
        self.cancel.lock().unwrap_or_else(|e| e.into_inner()).store(true, Ordering::Relaxed);
    }

    /// Start installing an update: only when nothing runs (and not quitting).
    /// Until `end_update`, every scan and clean is refused.
    pub fn claim_update(&self) -> Result<(), String> {
        self.claim(Busy::Updating)
            .map(drop)
            .map_err(|e| if e.starts_with("Sweep is busy") { "Install the update once the current scan or clean has finished".into() } else { e })
    }

    /// The update didn't install (failed, or this platform returned): back to idle.
    pub fn end_update(&self) {
        let mut b = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        if *b == Busy::Updating {
            *b = Busy::Idle;
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Nothing running and not quitting: a daily scan may start.
    pub fn is_idle(&self) -> bool {
        let b = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        *b == Busy::Idle && !self.quitting.load(Ordering::SeqCst)
    }

    pub fn schedule_state(&self) -> std::io::Result<ScheduleState> {
        let _g = self.schedule_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.store.load_schedule()
    }

    /// Load, change and save `schedule.json` under one lock (Decision 2).
    /// Returns the state saved.
    pub fn update_schedule(&self, change: impl FnOnce(&mut ScheduleState)) -> std::io::Result<ScheduleState> {
        let _g = self.schedule_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.store.load_schedule()?;
        change(&mut s);
        self.store.save_schedule(&s)?;
        Ok(s)
    }

    /// The pre-ticked total of the latest results, with the current
    /// exclusions applied (what the page would tick). `None`: no results.
    pub fn pre_ticked_total(&self) -> Result<Option<u64>, String> {
        Ok(self.results()?.map(|r| reminder::pre_ticked_total(&r.candidates)))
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
            Busy::Updating => "updating",
        };
        Status { busy, scan_id, clean_done, clean_total }
    }

    /// The sources, built from the settings as stored right now; unreadable
    /// settings are an error. `git` is shared by every item of one clean.
    fn sources_now(&self, git: &Arc<GitCache>, mode: delete::Mode) -> Result<Sources, String> {
        let s = self.settings()?;
        Ok(sources::standard_with(&s, git.clone(), effective_mode(mode, &s)))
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

/// Runs when a clean ends, after `IdleOnDrop` (declare it first so it drops
/// last), panic or not, window or no window (Decision 7): tells every page
/// the clean ended, and quits if Quit was chosen during it.
struct CleanEndOnDrop {
    app: AppHandle,
    st: Arc<AppState>,
}
impl Drop for CleanEndOnDrop {
    fn drop(&mut self) {
        let _ = self.app.emit("clean-done", ());
        crate::tray::refresh_total(&self.app);
        if self.st.quit_after_clean() {
            self.app.exit(0);
        }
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
    /// This clean's id, on every line it writes (the History page groups by it).
    run: String,
}

/// A clean's id: time, process and a per-process counter, so two cleans
/// can't share one even within a millisecond.
fn new_run_id() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{millis:x}-{:x}-{:x}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

impl<'a> HistoryLog<'a> {
    fn new(store: &'a Store) -> Self {
        HistoryLog { store, lock: Mutex::new(()), warned: AtomicBool::new(false), run: new_run_id() }
    }

    fn record(&self, path: &str, r: &CleanItemResult, dry_run: bool) -> Option<String> {
        let written = {
            let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            self.store.append_history(&[HistoryEntry {
                at: now_secs(),
                path: path.to_string(),
                outcome: r.outcome.clone(),
                dry_run,
                run: Some(self.run.clone()),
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

/// Entries the History page gets at most (the totals still cover every line).
const HISTORY_LIMIT: usize = 5_000;

/// The clean log, newest first, for the History page.
#[tauri::command]
pub async fn get_history(state: State<'_, Arc<AppState>>) -> Result<crate::store::HistoryRead, String> {
    blocking(state.inner().clone(), |st| st.store.read_history(HISTORY_LIMIT).map_err(|e| e.to_string())).await
}

/// Latest results, with the current exclusions applied (so "Never sweep this"
/// sticks across reloads and restarts).
#[tauri::command]
pub async fn get_results(state: State<'_, Arc<AppState>>) -> Result<Option<ScanResult>, String> {
    blocking(state.inner().clone(), |st| st.results()).await
}

impl AppState {
    /// Settings, or a refusal: never defaults standing in for unread exclusions.
    pub(crate) fn settings(&self) -> Result<Settings, String> {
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

/// Who started a scan. Only a daily scan runs at background priority
/// (Decision 14); none of them ever cleans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanOrigin {
    /// The page's Rescan (or its open-time rescan of stale results).
    User,
    /// "Rescan now" in the tray, with the window closed.
    Tray,
    /// The scheduler's once-a-day scan.
    Daily,
}

/// What `on_end` hears once the scan's state is Idle again and `scan-done`
/// is out.
#[derive(Clone, Copy, Debug)]
pub struct ScanEnd {
    pub origin: ScanOrigin,
    pub cancelled: bool,
}

pub type OnScanEnd = fn(&AppHandle, &Arc<AppState>, ScanEnd);

/// Runs a daily scan on the background pool; any other scan, or a daily one
/// whose pool couldn't be built, where it is (priority is only a hint).
fn run_on<T: Send>(origin: ScanOrigin, f: impl FnOnce() -> T + Send) -> T {
    if origin == ScanOrigin::Daily {
        if let Ok(pool) = crate::background::pool() {
            return pool.install(f);
        }
    }
    f()
}

/// Start a scan with id `scan_id` on its own thread. Every origin claims the
/// same `busy` state, so scans and cleans never overlap. A scan that runs to
/// the end is saved and counts as the day's scan (`lastScanAt`).
pub fn start_scan(
    app: AppHandle,
    st: Arc<AppState>,
    scan_id: String,
    origin: ScanOrigin,
    on_end: OnScanEnd,
) -> Result<(), String> {
    st.claim_scan(&scan_id)?;
    let idle = IdleOnDrop(st.clone());
    let cancel = Arc::new(AtomicBool::new(false));
    *st.cancel.lock().unwrap() = cancel.clone();
    let settings = st.settings()?;
    std::thread::Builder::new()
        .name(format!("sweep-scan-{origin:?}"))
        .spawn(move || {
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
            let result = run_on(origin, || sweep::run_scan(&input, &cancel, &sink));
            let cancelled = result.cancelled;
            if !cancelled {
                let _ = st.store.save_last_scan(&result);
                let finished = result.finished_at.unwrap_or_else(now_secs);
                let _ = st.update_schedule(|s| s.last_scan_at = Some(finished));
            }
            done.done = ScanDone { scan_id, skipped_dirs: result.skipped_dirs, cancelled };
            *st.last.lock().unwrap() = Some(result);
            drop(idle);
            drop(done);
            on_end(&app, &st, ScanEnd { origin, cancelled });
        })
        .map(|_| ())
        .map_err(|e| format!("Couldn't start the scan: {e}"))
}

/// Start a scan with a caller-chosen id (so the UI can match events that
/// arrive before this call returns).
#[tauri::command(async)]
pub fn scan_start(app: AppHandle, state: State<'_, Arc<AppState>>, scan_id: String) -> Result<(), String> {
    start_scan(app, state.inner().clone(), scan_id, ScanOrigin::User, crate::schedule::scan_ended)
}

#[tauri::command]
pub fn scan_cancel(state: State<'_, Arc<AppState>>) {
    state.cancel_scan();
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
    recycle: bool,
) -> Result<CleanResponse, String> {
    let st: Arc<AppState> = state.inner().clone();
    // Claim before reading the results, so no scan can replace them between
    // the check below and the clean.
    st.claim_clean()?;
    // `end` before `idle`: on every way out (an early `?` too) Idle is set
    // first, then the clean's end runs.
    let end = CleanEndOnDrop { app: app.clone(), st: st.clone() };
    let idle = IdleOnDrop(st.clone());
    let cands = st.select(&scan_id, ids)?;
    let settings = st.settings()?;
    st.clean_started(cands.len());
    let stop = st.clean_stop.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _end = end;
        let _idle = idle;
        // The mode the user confirmed, or dry run if settings say so: a
        // mismatch can only make the clean safer.
        let dry = dry_run || settings.dry_run;
        // The mode the user confirmed, or Recycle Bin if settings say so (now
        // or when an item's sources are built): only ever the safer one.
        let mode = effective_mode(if recycle { delete::Mode::Recycle } else { delete::Mode::Permanent }, &settings);
        // Exclusions are read again per item: one added mid-clean counts.
        let history = HistoryLog::new(&st.store);
        // Returned with the results, not sent as events: an event could
        // arrive after the reply and never be shown.
        let notes = Mutex::new(Vec::new());
        let results = clean::run_clean(&cands, &|git: &Arc<GitCache>| st.sources_now(git, mode), &stop, dry, &|r| {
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
                        CleanOutcome::Freed { .. } | CleanOutcome::Recycled { .. } => {
                            scan.candidates.retain(|c| c.id != r.id)
                        }
                        CleanOutcome::Partial { freed, .. } | CleanOutcome::PartlyRecycled { bytes: freed, .. } => {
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
    .map_err(|e| format!("clean task failed: {e}"))
}

/// The safer of the confirmed mode and the settings: Recycle Bin wins.
fn effective_mode(confirmed: delete::Mode, settings: &Settings) -> delete::Mode {
    if confirmed == delete::Mode::Recycle || settings.recycle {
        delete::Mode::Recycle
    } else {
        delete::Mode::Permanent
    }
}

/// What is running now: a UI reloaded mid-scan attaches to the running
/// scan's events instead of starting one; mid-clean it shows the clean.
#[tauri::command]
pub fn scan_status(state: State<'_, Arc<AppState>>) -> Status {
    state.status()
}

/// Stop the running clean after the items already started ("Stopped by
/// you" for the rest).
#[tauri::command]
pub fn clean_cancel(state: State<'_, Arc<AppState>>) {
    let _ = state.request_stop(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CleanOutcome;
    use crate::sources::project::SkipSet;
    use crate::sources::projects_only;
    use crate::testutil::{tmp, write};
    use crate::reminder::ScheduleState;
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
            let srcs = st.sources_now(&git, delete::Mode::Permanent).unwrap();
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
        assert!(st.sources_now(&git, delete::Mode::Permanent).is_err());
    }

    #[test]
    fn exiting_is_blocked_only_while_cleaning() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        assert!(!st.blocks_exit());
        drop(st.claim(Busy::Scanning).unwrap());
        assert!(!st.blocks_exit(), "a scan can be interrupted");
        *st.busy.lock().unwrap() = Busy::Idle;
        drop(st.claim(Busy::Cleaning).unwrap());
        assert!(st.blocks_exit());
    }

    #[test]
    fn stop_sets_the_clean_flag_only_while_cleaning() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        // Idle: nothing to stop; closing can happen at once.
        assert!(!st.request_stop(false));
        assert!(!st.clean_stop.load(Ordering::SeqCst));
        drop(st.claim(Busy::Cleaning).unwrap());
        assert!(!st.request_stop(false), "mid-clean: no quit now");
        assert!(st.clean_stop.load(Ordering::SeqCst));
        assert!(!st.quit_after_clean(), "stop alone never quits");
        assert!(!st.request_stop(true), "mid-clean: the quit waits");
        assert!(st.quit_after_clean(), "the quit happens when the clean ends");
    }

    #[test]
    fn quit_asked_when_idle_happens_at_once() {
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
    fn a_quit_request_is_used_once() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        drop(st.claim(Busy::Cleaning).unwrap());
        assert!(!st.request_stop(true));
        *st.busy.lock().unwrap() = Busy::Idle;
        assert!(st.quit_after_clean());
        assert!(!st.quit_after_clean(), "a later clean must not quit");
        assert!(st.request_stop(true), "idle: quit at once");
        assert!(!st.quit_after_clean(), "the immediate quit used the request");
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
    fn one_clean_writes_one_run_id_and_the_next_clean_another() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path().to_path_buf());
        let r = CleanItemResult { id: "p".into(), outcome: CleanOutcome::Freed { bytes: 1 } };
        let first = HistoryLog::new(&store);
        first.record("a", &r, false);
        first.record("b", &r, false);
        HistoryLog::new(&store).record("c", &r, false);
        let h = store.read_history(10).unwrap();
        let runs: Vec<_> = h.entries.iter().map(|e| e.run.clone().unwrap()).collect();
        assert_eq!(runs[1], runs[2]);
        assert_ne!(runs[0], runs[1]);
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
            docker: None,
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

    #[test]
    fn once_quit_is_chosen_no_scan_or_clean_starts() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        assert!(st.is_idle());
        assert!(st.request_quit(), "idle: quit at once");
        assert!(!st.is_idle(), "quitting is not idle");
        assert!(st.claim_scan("x").is_err());
        assert!(st.claim_clean().is_err());
        assert_eq!(st.status().busy, "idle", "nothing was claimed");
    }

    #[test]
    fn quit_mid_clean_waits_for_it_and_refuses_new_work() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        st.claim_clean().unwrap();
        assert!(st.blocks_exit());
        assert!(!st.request_quit(), "mid-clean: quit waits");
        assert!(st.clean_stop.load(Ordering::SeqCst), "the clean stops after the items started");
        *st.busy.lock().unwrap() = Busy::Idle;
        assert!(st.claim_scan("x").is_err(), "no scan between the clean and the quit");
        assert!(st.quit_after_clean());
    }

    #[test]
    fn the_process_exits_only_on_quit_and_never_mid_clean() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        assert!(!st.exit_allowed(None), "the last window closed: stay in the tray");
        assert!(st.exit_allowed(Some(0)), "Quit while idle");
        st.claim_scan("x").unwrap();
        assert!(st.exit_allowed(Some(0)), "Quit while scanning");
        assert!(!st.exit_allowed(None));
        *st.busy.lock().unwrap() = Busy::Idle;
        st.claim_clean().unwrap();
        assert!(!st.exit_allowed(Some(0)), "never mid-clean");
        assert!(!st.exit_allowed(None));
    }

    #[test]
    fn quit_cancels_a_running_scan() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        st.claim_scan("x").unwrap();
        let cancel = st.cancel.lock().unwrap().clone();
        assert!(st.request_quit(), "a scan can be interrupted");
        assert!(cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn is_idle_only_when_nothing_runs() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        st.claim_scan("x").unwrap();
        assert!(!st.is_idle());
        *st.busy.lock().unwrap() = Busy::Idle;
        st.claim_clean().unwrap();
        assert!(!st.is_idle());
    }

    #[test]
    fn an_update_installs_only_when_idle_and_blocks_scans_and_cleans_meanwhile() {
        let (_t, root) = tmp();
        let (_s, st) = state_with(scan(vec![root.clone()]));
        st.claim_clean().unwrap();
        let refused = st.claim_update().unwrap_err();
        assert!(refused.contains("once the current scan or clean has finished"), "{refused}");
        *st.busy.lock().unwrap() = Busy::Idle;

        st.claim_update().unwrap();
        assert!(!st.is_idle(), "the daily scan waits");
        assert!(st.claim_scan("x").is_err());
        assert!(st.claim_clean().is_err());
        assert_eq!(st.status().busy, "updating");

        st.end_update();
        assert!(st.is_idle());
        st.claim_scan("y").unwrap();
        st.end_update(); // only ends an update, never a scan
        assert!(!st.is_idle());
    }

    #[test]
    fn schedule_updates_keep_the_other_fields() {
        let t = tempfile::tempdir().unwrap();
        let st = AppState::new(Store::new(t.path().to_path_buf()));
        assert_eq!(st.schedule_state().unwrap(), ScheduleState::default());
        st.update_schedule(|s| s.paused_until = Some(5)).unwrap();
        let s = st.update_schedule(|s| s.last_scan_at = Some(9)).unwrap();
        assert_eq!((s.last_scan_at, s.paused_until), (Some(9), Some(5)));
        assert_eq!(st.schedule_state().unwrap(), s);
    }

    #[test]
    fn concurrent_schedule_updates_are_not_lost() {
        let t = tempfile::tempdir().unwrap();
        let st = Arc::new(AppState::new(Store::new(t.path().to_path_buf())));
        let hs: Vec<_> = (0..4)
            .map(|_| {
                let st = st.clone();
                std::thread::spawn(move || {
                    for _ in 0..10 {
                        st.update_schedule(|s| s.notified_total = Some(s.notified_total.unwrap_or(0) + 1)).unwrap();
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        assert_eq!(st.schedule_state().unwrap().notified_total, Some(40));
    }

    #[test]
    fn pre_ticked_total_counts_what_the_page_would_tick_after_exclusions() {
        let (_t, root) = tmp();
        for p in ["keep", "skip", "later"] {
            write(&root.join(format!("{p}/package.json")), 2);
            write(&root.join(format!("{p}/node_modules/x.bin")), 10);
        }
        let mut r = scan(vec![root.clone()]);
        assert_eq!(r.candidates.len(), 3);
        for c in r.candidates.iter_mut() {
            c.size = Some(1000);
            c.pre_ticked = !c.path.ends_with(r"later\node_modules");
        }
        let (_s, st) = state_with(r);
        let skip = root.join("skip").to_string_lossy().into_owned();
        st.store.save_settings(&Settings { path_exclusions: vec![skip], ..Settings::default() }).unwrap();
        assert_eq!(st.pre_ticked_total().unwrap(), Some(1000), "only `keep` counts");
    }

    #[test]
    fn no_results_means_no_total() {
        let t = tempfile::tempdir().unwrap();
        let st = AppState::new(Store::new(t.path().to_path_buf()));
        assert_eq!(st.pre_ticked_total().unwrap(), None);
    }

    #[test]
    fn only_a_daily_scan_runs_on_background_threads() {
        use rayon::prelude::*;
        assert!(run_on(ScanOrigin::Daily, || {
            (0..64).into_par_iter().all(|_| crate::proc::on_background_thread())
        }));
        assert!(!run_on(ScanOrigin::User, crate::proc::on_background_thread));
        assert!(!run_on(ScanOrigin::Tray, crate::proc::on_background_thread));
    }

    #[test]
    fn a_daily_scan_deletes_nothing() {
        // An old, clean, pre-tickable project: the daily scan only marks it.
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/a.bin"), 10);
        let input = ScanInput {
            scan_id: "daily-1".into(),
            now: now_secs() + 365 * 86_400,
            age_days: 30,
            sources: projects_only(vec![root.clone()], SkipSet::new(Vec::<PathBuf>::new(), &[], None)),
        };
        struct NoSink;
        impl ScanSink for NoSink {
            fn found(&self, _: &Candidate) {}
            fn sized(&self, _: &str, _: u64, _: Option<&str>) {}
        }
        let r = run_on(ScanOrigin::Daily, || sweep::run_scan(&input, &AtomicBool::new(false), &NoSink));
        assert!(r.candidates[0].pre_ticked, "setup: pre-ticked");
        assert!(root.join("p/node_modules/a.bin").exists(), "a background scan never deletes");
    }

    #[test]
    fn the_recycle_bin_wins_over_a_permanent_delete() {
        let on = Settings { recycle: true, ..Settings::default() };
        let off = Settings::default();
        assert_eq!(effective_mode(delete::Mode::Permanent, &off), delete::Mode::Permanent);
        assert_eq!(effective_mode(delete::Mode::Recycle, &off), delete::Mode::Recycle, "confirmed");
        assert_eq!(effective_mode(delete::Mode::Permanent, &on), delete::Mode::Recycle, "turned on since");
        assert_eq!(effective_mode(delete::Mode::Recycle, &on), delete::Mode::Recycle);
    }
}
