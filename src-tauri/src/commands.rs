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

    // Run the (blocking, CPU/IO heavy) scan off the async runtime thread.
    let scan_path = root_path.clone();
    let app_for_thread = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let progress = Arc::new(Progress::default());

        // Progress emitter: poll atomics every 120ms until `done` flips.
        let done = Arc::new(AtomicBool::new(false));
        let p2 = progress.clone();
        let d2 = done.clone();
        let app2 = app_for_thread.clone();
        let emitter = thread::spawn(move || {
            while !d2.load(Ordering::Relaxed) {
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

    let mut guard = state.lock().map_err(|_| "state poisoned".to_string())?;
    guard.root_path = Some(root_path);
    guard.root = Some(tree);
    guard.summary = Some(summary.clone());

    Ok(summary)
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
    with_node(&state, &path, |node, p| queries::children_of(node, p))
}

#[tauri::command]
pub fn get_treemap(state: State<'_, SharedScan>, path: String) -> Result<Vec<TreemapItem>, String> {
    with_node(&state, &path, |node, p| queries::treemap_of(node, p))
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
