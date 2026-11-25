use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tauri::{Emitter, State};

use crate::drives::DriveInfo;
use crate::exclude::Excluder;
use crate::model::{CategoryUsage, FileNode, FileView, NodeView, ScanSummary, TreemapItem};
use crate::scan::{build_tree, Progress};
use crate::queries;

/// Held scan result. `root` is the tree; `root_path` is its absolute location.
#[derive(Default)]
pub struct ScanState {
    pub root_path: Option<PathBuf>,
    pub root: Option<FileNode>,
    pub summary: Option<ScanSummary>,
    /// Bumped by every new scan and by `clear`: only the scan holding the
    /// current number may store its result.
    generation: u64,
    /// The running scan's progress (its cancel flag stops the walk).
    running: Option<Arc<Progress>>,
}

impl ScanState {
    /// A new scan starts: the one before it (if still running) is stopped,
    /// and this one is the only one whose result will be kept.
    pub fn begin(&mut self) -> (u64, Arc<Progress>) {
        if let Some(old) = self.running.take() {
            old.cancel.store(true, Ordering::Relaxed);
        }
        self.generation += 1;
        let p = Arc::new(Progress::default());
        self.running = Some(p.clone());
        (self.generation, p)
    }

    /// Keep a finished scan's result, if it is still the wanted one.
    /// `Ok(old tree)` / `Err(this tree)`: a tree to drop by the caller, off
    /// the lock (a big one takes a while to free).
    pub fn finish(
        &mut self,
        generation: u64,
        root_path: PathBuf,
        tree: FileNode,
        summary: ScanSummary,
    ) -> Result<Option<FileNode>, FileNode> {
        if generation != self.generation {
            return Err(tree);
        }
        self.running = None;
        self.root_path = Some(root_path);
        self.summary = Some(summary);
        Ok(self.root.replace(tree))
    }

    /// The window closed (spec: idle footprint): stop a running scan and
    /// hand back the held tree, for the caller to drop off the event loop.
    pub fn clear(&mut self) -> Option<FileNode> {
        if let Some(p) = self.running.take() {
            p.cancel.store(true, Ordering::Relaxed);
        }
        self.generation += 1;
        self.root_path = None;
        self.summary = None;
        self.root.take()
    }
}

pub type SharedScan = Mutex<ScanState>;

#[derive(Clone, Serialize)]
struct ScanProgressEvent {
    files: u64,
    bytes: u64,
    inaccessible: u64,
    excluded: u64,
    done: bool,
}

#[tauri::command]
pub async fn scan(
    app: tauri::AppHandle,
    state: State<'_, SharedScan>,
    path: String,
    excludes: Option<Vec<String>>,
) -> Result<ScanSummary, String> {
    let root_path = PathBuf::from(&path);
    if !root_path.exists() {
        return Err(format!("Path does not exist: {path}"));
    }

    // Drive total/free for the volume containing `path`.
    let (drive_total, drive_free) = crate::drives::space_for_path(&root_path);

    let excluder = Excluder::new(&excludes.unwrap_or_default());

    let (generation, progress) = state.lock().map_err(|_| "state poisoned".to_string())?.begin();

    // Run the (blocking, CPU/IO heavy) scan off the async runtime thread.
    let scan_path = root_path.clone();
    let app_for_thread = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {

        // Progress emitter: poll atomics every 120ms until `done` flips.
        let done = Arc::new(AtomicBool::new(false));
        let p2 = progress.clone();
        let d2 = done.clone();
        let app2 = app_for_thread.clone();
        let emitter = thread::spawn(move || {
            // A stopped scan says nothing more (a newer one may be listening).
            while !d2.load(Ordering::Relaxed) && !p2.cancel.load(Ordering::Relaxed) {
                let _ = app2.emit(
                    "scan-progress",
                    ScanProgressEvent {
                        files: p2.files.load(Ordering::Relaxed),
                        bytes: p2.bytes.load(Ordering::Relaxed),
                        inaccessible: p2.inaccessible.load(Ordering::Relaxed),
                        excluded: p2.excluded.load(Ordering::Relaxed),
                        done: false,
                    },
                );
                thread::sleep(Duration::from_millis(120));
            }
        });

        let tree = build_tree(&scan_path, &excluder, &progress);
        done.store(true, Ordering::Relaxed);
        let _ = emitter.join();

        let files = progress.files.load(Ordering::Relaxed);
        let bytes = progress.bytes.load(Ordering::Relaxed);
        let inaccessible = progress.inaccessible.load(Ordering::Relaxed);
        let excluded = progress.excluded.load(Ordering::Relaxed);

        // Final progress event.
        let _ = app_for_thread.emit(
            "scan-progress",
            ScanProgressEvent {
                files,
                bytes,
                inaccessible,
                excluded,
                done: true,
            },
        );

        (tree, files, bytes, inaccessible, excluded)
    })
    .await
    .map_err(|e| format!("scan task failed: {e}"))?;

    let (tree, item_count, total_bytes, inaccessible, excluded) = result;
    let tree = tree.ok_or_else(|| "Could not read the selected path".to_string())?;

    let summary = ScanSummary {
        root_path: root_path.to_string_lossy().into_owned(),
        total_bytes,
        item_count,
        inaccessible,
        excluded,
        drive_total,
        drive_free,
    };

    let kept = state.lock().map_err(|_| "state poisoned".to_string())?.finish(generation, root_path, tree, summary.clone());
    // Freed off the lock and off this thread: the UI's queries wait on the lock.
    let (result, drop_me) = match kept {
        Ok(old) => (Ok(summary), old),
        Err(stale) => (Err("Scan stopped".to_string()), Some(stale)),
    };
    if let Some(t) = drop_me {
        thread::spawn(move || drop(t));
    }
    result
}

fn with_node<T>(
    state: &State<'_, SharedScan>,
    path: &str,
    f: impl FnOnce(&FileNode, &std::path::Path) -> T,
) -> Result<T, String> {
    let guard = state.lock().map_err(|_| "state poisoned".to_string())?;
    let root = guard.root.as_ref().ok_or("No scan yet")?;
    let root_path = guard.root_path.as_ref().ok_or("No scan yet")?;
    let target = PathBuf::from(path);
    let (node, node_path) = queries::find_node(root, root_path, &target)
        .ok_or_else(|| format!("Path not in scan: {path}"))?;
    Ok(f(node, &node_path))
}

#[tauri::command]
pub fn get_children(state: State<'_, SharedScan>, path: String) -> Result<Vec<NodeView>, String> {
    with_node(&state, &path, queries::children_of)
}

#[tauri::command]
pub fn get_treemap(state: State<'_, SharedScan>, path: String) -> Result<Vec<TreemapItem>, String> {
    with_node(&state, &path, queries::treemap_of)
}

#[tauri::command]
pub fn get_largest_files(
    state: State<'_, SharedScan>,
    limit: usize,
) -> Result<Vec<FileView>, String> {
    let guard = state.lock().map_err(|_| "state poisoned".to_string())?;
    let root = guard.root.as_ref().ok_or("No scan yet")?;
    let root_path = guard.root_path.as_ref().ok_or("No scan yet")?;
    Ok(queries::largest_files(root, root_path, limit))
}

#[tauri::command]
pub fn get_type_breakdown(state: State<'_, SharedScan>) -> Result<Vec<CategoryUsage>, String> {
    let guard = state.lock().map_err(|_| "state poisoned".to_string())?;
    let root = guard.root.as_ref().ok_or("No scan yet")?;
    Ok(queries::type_breakdown(root))
}

#[tauri::command]
pub fn list_drives() -> Vec<DriveInfo> {
    crate::drives::list()
}

#[tauri::command]
pub fn open_in_explorer(path: String) -> Result<(), String> {
    use std::process::Command;
    let p = std::path::Path::new(&path);
    let is_dir = p.is_dir();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let arg = if is_dir {
            format!("\"{path}\"")
        } else {
            format!("/select,\"{path}\"")
        };
        Command::new("explorer")
            .raw_arg(arg)
            .spawn()
            .map_err(|e| format!("Failed to open Explorer: {e}"))?;
        // explorer.exe returns exit code 1 even on success; spawn() is enough.
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = is_dir;
        Command::new("xdg-open")
            .arg(&path)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> FileNode {
        FileNode { name: "r".into(), size: 1, is_dir: true, children: vec![] }
    }

    fn summary() -> ScanSummary {
        ScanSummary {
            root_path: "C:\\r".into(),
            total_bytes: 1,
            item_count: 1,
            inaccessible: 0,
            excluded: 0,
            drive_total: 0,
            drive_free: 0,
        }
    }

    #[test]
    fn the_newest_scan_wins_and_stops_the_one_before() {
        let mut s = ScanState::default();
        let (g1, p1) = s.begin();
        let (g2, _p2) = s.begin();
        assert!(p1.cancel.load(Ordering::Relaxed), "the older walk is stopped");
        assert!(s.finish(g1, "C:\\a".into(), node(), summary()).is_err(), "a stale result is dropped");
        assert!(s.root.is_none());
        assert!(matches!(s.finish(g2, "C:\\b".into(), node(), summary()), Ok(None)));
        assert!(s.root.is_some());
        let (g3, _) = s.begin();
        assert!(matches!(s.finish(g3, "C:\\c".into(), node(), summary()), Ok(Some(_))), "the old tree is handed back");
    }

    #[test]
    fn closing_the_window_drops_the_tree_and_stops_a_running_scan() {
        let mut s = ScanState::default();
        let (g, _) = s.begin();
        assert!(s.finish(g, "C:\\a".into(), node(), summary()).is_ok());
        assert!(s.clear().is_some(), "the held tree is handed back to be dropped");
        assert!(s.root.is_none() && s.summary.is_none() && s.root_path.is_none());

        let (g, p) = s.begin();
        assert!(s.clear().is_none());
        assert!(p.cancel.load(Ordering::Relaxed), "the running walk is stopped");
        assert!(s.finish(g, "C:\\a".into(), node(), summary()).is_err(), "and its result never stored");
    }
}
