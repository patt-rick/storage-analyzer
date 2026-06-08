# Storage Analyzer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Tauri 2 desktop app that scans a user-picked drive/folder and shows what's taking up space via a sortable folder tree, a treemap, a largest-files list, and a by-type breakdown, with "open in Explorer".

**Architecture:** Rust backend scans into an in-memory nested size tree held in Tauri managed state; the frontend (vanilla TS) drives the scan and then issues lazy query commands (`get_children`, `get_treemap`, `get_largest_files`, `get_type_breakdown`) against that tree. Parallel scanning via `rayon` with lock-free atomic progress counters emitted as `scan-progress` events.

**Tech Stack:** Tauri 2.x, Rust (rayon, sysinfo, serde), vanilla TypeScript + Vite, HTML canvas treemap, `tauri-plugin-dialog` for folder picking.

**Environment notes (this machine):**
- The home dir `C:/Users/Patrick Ackom` is itself a git repo. This project has its OWN repo at `Desktop/repos/storage-analyzer`. Always confirm `git rev-parse --show-toplevel` ends in `storage-analyzer` before committing.
- Windows Defender can lock freshly-extracted files during `npm install` (intermittent EPERM). Retry installs rather than changing AV settings.
- Run all Rust commands from inside `src-tauri/`.

---

## File Structure

```
storage-analyzer/
  package.json                # frontend deps + scripts (tauri, vite)
  index.html                  # app shell
  vite.config.ts
  tsconfig.json
  src/
    main.ts                   # app bootstrap, wiring
    api.ts                    # typed wrappers around invoke() + event listeners
    state.ts                  # frontend app state (current path, scan summary)
    views/
      tree.ts                 # sortable folder tree view
      treemap.ts              # squarified treemap canvas renderer
      largest.ts              # largest-files list
      bytype.ts               # by-type breakdown
    format.ts                 # humanFileSize() etc.
    styles.css
  src-tauri/
    Cargo.toml
    tauri.conf.json
    capabilities/default.json
    src/
      lib.rs                  # Tauri builder, command registration, run()
      main.rs                 # calls lib::run()
      model.rs                # FileNode, NodeView, summaries (serde types)
      categories.rs           # extension -> category mapping
      scan.rs                 # parallel tree builder + progress atomics
      queries.rs              # get_children/largest/type/treemap over the tree
      commands.rs             # #[tauri::command] fns + managed state
      drives.rs               # list_drives via sysinfo
```

Split rationale: each Rust module has one responsibility and is unit-testable in isolation (`categories`, `scan`, `queries` have pure logic with tests; `commands`/`drives` are thin Tauri glue). Frontend views are one file per panel so each stays small.

---

## Task 0: Scaffold Tauri 2 + vanilla-TS project

**Files:** creates `package.json`, `index.html`, `src/`, `src-tauri/` (via scaffolder).

- [ ] **Step 1: Scaffold into a temp subdir**

The project root already contains `docs/`, `.gitignore`, `.git`. Scaffold into a subdir to avoid the scaffolder refusing a non-empty dir, then move files up.

Run from `storage-analyzer/`:
```bash
npm create tauri-app@latest app -- -m npm -t vanilla-ts --tauri-version 2 -y --identifier com.storageanalyzer.app
```
Expected: creates `./app/` with `package.json`, `index.html`, `src/`, `src-tauri/`.

- [ ] **Step 2: Move scaffold contents into project root**

```bash
# move all files including dotfiles, but NOT app/'s own . and ..
mv app/* app/.[!.]* . 2>/dev/null; rmdir app
ls
```
Expected: `package.json`, `index.html`, `src/`, `src-tauri/`, `docs/`, `.gitignore` present; no `app/`.
If `mv` collides on `.gitignore`, keep the existing root `.gitignore` (ours already covers target/ and node_modules/): `rm -f app/.gitignore` before the move.

- [ ] **Step 3: Install frontend deps**

```bash
npm install
```
Expected: `node_modules/` created. If EPERM appears, re-run `npm install` until clean.

- [ ] **Step 4: Verify the app builds and launches**

```bash
npm run tauri dev
```
Expected: a desktop window opens showing the default Tauri vanilla-ts page. First run compiles Rust (slow). Close the window to stop.
If it fails to compile, STOP and resolve toolchain issues (MSVC build tools / WebView2) before continuing.

- [ ] **Step 5: Commit**

```bash
git add -A && git rev-parse --show-toplevel
git commit -m "chore: scaffold Tauri 2 vanilla-ts project"
```
Confirm toplevel ends in `storage-analyzer` before committing.

---

## Task 1: Rust data model + category mapping (with tests)

**Files:**
- Create: `src-tauri/src/model.rs`
- Create: `src-tauri/src/categories.rs`
- Modify: `src-tauri/src/lib.rs` (add `mod model; mod categories;`)

- [ ] **Step 1: Write the model types**

Create `src-tauri/src/model.rs`:
```rust
use serde::Serialize;

/// Nested size tree. `size` is bytes; for dirs it is the bottom-up sum.
#[derive(Debug, Clone, Serialize)]
pub struct FileNode {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    pub children: Vec<FileNode>,
}

/// A child row returned to the frontend (carries absolute path).
#[derive(Debug, Clone, Serialize)]
pub struct NodeView {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    pub child_count: usize,
}

/// A single file row (largest-files list).
#[derive(Debug, Clone, Serialize)]
pub struct FileView {
    pub name: String,
    pub path: String,
    pub size: u64,
}

/// Usage grouped by category.
#[derive(Debug, Clone, Serialize)]
pub struct CategoryUsage {
    pub category: String,
    pub bytes: u64,
    pub count: u64,
}

/// Result of a scan.
#[derive(Debug, Clone, Serialize)]
pub struct ScanSummary {
    pub root_path: String,
    pub total_bytes: u64,
    pub item_count: u64,
    pub inaccessible: u64,
    pub drive_total: u64,
    pub drive_free: u64,
}
```

- [ ] **Step 2: Write the failing category test**

Create `src-tauri/src/categories.rs`:
```rust
//! Maps a file extension to a human category for the by-type breakdown.

pub fn categorize(extension: &str) -> &'static str {
    let _ = extension;
    todo!()
}

#[cfg(test)]
mod tests {
    use super::categorize;

    #[test]
    fn known_extensions_map_to_categories() {
        assert_eq!(categorize("mp4"), "Video");
        assert_eq!(categorize("MKV"), "Video"); // case-insensitive
        assert_eq!(categorize("jpg"), "Images");
        assert_eq!(categorize("pdf"), "Documents");
        assert_eq!(categorize("zip"), "Archives");
        assert_eq!(categorize("rs"), "Code");
        assert_eq!(categorize("exe"), "Executables");
        assert_eq!(categorize("mp3"), "Audio");
    }

    #[test]
    fn unknown_extension_is_other() {
        assert_eq!(categorize("xyzzy"), "Other");
        assert_eq!(categorize(""), "Other");
    }
}
```
Add to `src-tauri/src/lib.rs` near the top (after existing content): `mod model;` and `mod categories;`.

- [ ] **Step 3: Run the test to verify it fails**

```bash
cd src-tauri && cargo test categorize
```
Expected: compiles, panics in `categorize` (`not yet implemented`).

- [ ] **Step 4: Implement `categorize`**

Replace the body in `categories.rs`:
```rust
pub fn categorize(extension: &str) -> &'static str {
    match extension.to_ascii_lowercase().as_str() {
        "mp4" | "mkv" | "mov" | "avi" | "wmv" | "flv" | "webm" | "m4v" | "mpg" | "mpeg" => "Video",
        "mp3" | "flac" | "wav" | "aac" | "ogg" | "m4a" | "wma" => "Audio",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tiff" | "svg" | "heic" | "raw" => "Images",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "rtf" | "odt" | "csv" => "Documents",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" => "Archives",
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "c" | "cpp" | "h" | "hpp" | "java" | "go" | "rb" | "php" | "cs" | "html" | "css" | "json" | "toml" | "yaml" | "yml" => "Code",
        "exe" | "msi" | "dll" | "bat" | "cmd" | "sys" | "msix" | "appx" => "Executables",
        _ => "Other",
    }
}
```

- [ ] **Step 5: Run the test to verify it passes**

```bash
cd src-tauri && cargo test categorize
```
Expected: 2 tests pass.

- [ ] **Step 6: Commit**

```bash
git add -A && git commit -m "feat: add model types and extension categorizer"
```

---

## Task 2: Parallel scan tree builder (with tests)

**Files:**
- Create: `src-tauri/src/scan.rs`
- Modify: `src-tauri/src/Cargo.toml` (add `rayon`)
- Modify: `src-tauri/src/lib.rs` (`mod scan;`)

- [ ] **Step 1: Add rayon dependency**

In `src-tauri/Cargo.toml` under `[dependencies]` add:
```toml
rayon = "1"
```

- [ ] **Step 2: Write the scan module with a failing test**

Create `src-tauri/src/scan.rs`:
```rust
//! Parallel recursive scanner: builds a nested FileNode tree with bottom-up
//! sizes. Symlinks/junctions are not followed. Inaccessible dirs are skipped
//! and counted. Progress is tracked via lock-free atomics.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;

use crate::model::FileNode;

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub inaccessible: AtomicU64,
}

/// Build the tree rooted at `path`. Returns None if `path` itself can't be
/// stat-ed or is a symlink.
pub fn build_tree(path: &Path, progress: &Progress) -> Option<FileNode> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let ft = meta.file_type();

    if ft.is_symlink() {
        return None; // never follow symlinks/junctions
    }

    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());

    if ft.is_file() {
        let size = meta.len();
        progress.files.fetch_add(1, Ordering::Relaxed);
        progress.bytes.fetch_add(size, Ordering::Relaxed);
        return Some(FileNode { name, size, is_dir: false, children: vec![] });
    }

    if ft.is_dir() {
        let entries: Vec<std::path::PathBuf> = match std::fs::read_dir(path) {
            Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.path()).collect(),
            Err(_) => {
                progress.inaccessible.fetch_add(1, Ordering::Relaxed);
                return Some(FileNode { name, size: 0, is_dir: true, children: vec![] });
            }
        };

        let mut children: Vec<FileNode> = entries
            .par_iter()
            .filter_map(|child| build_tree(child, progress))
            .collect();

        children.sort_unstable_by(|a, b| b.size.cmp(&a.size));
        let size = children.iter().map(|c| c.size).sum();
        return Some(FileNode { name, size, is_dir: true, children });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path, bytes: usize) {
        fs::write(path, vec![0u8; bytes]).unwrap();
    }

    #[test]
    fn aggregates_sizes_bottom_up_and_sorts() {
        let dir = std::env::temp_dir().join("sa_test_agg");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        write(&dir.join("a.txt"), 100);
        write(&dir.join("sub").join("b.txt"), 300);
        write(&dir.join("sub").join("c.txt"), 50);

        let progress = Progress::default();
        let tree = build_tree(&dir, &progress).unwrap();

        assert!(tree.is_dir);
        assert_eq!(tree.size, 450); // 100 + 300 + 50
        // children sorted largest-first: "sub" (350) before "a.txt" (100)
        assert_eq!(tree.children[0].name, "sub");
        assert_eq!(tree.children[0].size, 350);
        assert_eq!(tree.children[1].name, "a.txt");
        assert_eq!(progress.files.load(Ordering::Relaxed), 3);
        assert_eq!(progress.bytes.load(Ordering::Relaxed), 450);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_file_root() {
        let dir = std::env::temp_dir().join("sa_test_file");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("only.bin");
        write(&f, 42);

        let progress = Progress::default();
        let tree = build_tree(&f, &progress).unwrap();
        assert!(!tree.is_dir);
        assert_eq!(tree.size, 42);
        assert!(tree.children.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
```
Add `mod scan;` to `lib.rs`.

- [ ] **Step 3: Run tests to verify they pass**

(The implementation is included above since the logic is the unit under test.)
```bash
cd src-tauri && cargo test --lib scan
```
Expected: both `scan::tests` pass. If `rayon` isn't downloaded yet, cargo fetches it first.

- [ ] **Step 4: Commit**

```bash
git add -A && git commit -m "feat: parallel recursive scan tree builder with progress atomics"
```

---

## Task 3: Tauri managed state + scan command + progress events

**Files:**
- Create: `src-tauri/src/commands.rs`
- Modify: `src-tauri/src/lib.rs` (register state + commands, `mod commands;`)
- Modify: `src-tauri/Cargo.toml` (add `sysinfo`)

- [ ] **Step 1: Add sysinfo dependency**

In `src-tauri/Cargo.toml` `[dependencies]`:
```toml
sysinfo = "0.32"
```

- [ ] **Step 2: Create the state + scan command**

Create `src-tauri/src/commands.rs`:
```rust
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tauri::{Emitter, Manager, State};

use crate::model::{FileNode, ScanSummary};
use crate::scan::{build_tree, Progress};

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
    done: bool,
}

#[tauri::command]
pub async fn scan(
    app: tauri::AppHandle,
    state: State<'_, SharedScan>,
    path: String,
) -> Result<ScanSummary, String> {
    let root_path = PathBuf::from(&path);
    if !root_path.exists() {
        return Err(format!("Path does not exist: {path}"));
    }

    // Drive total/free for the volume containing `path`.
    let (drive_total, drive_free) = crate::drives::space_for_path(&root_path);

    // Run the (blocking, CPU/IO heavy) scan off the async runtime thread.
    let scan_path = root_path.clone();
    let app_for_thread = app.clone();
    let summary = tauri::async_runtime::spawn_blocking(move || {
        let progress = std::sync::Arc::new(Progress::default());

        // Progress emitter: poll atomics every 120ms until `done` flips.
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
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
                        done: false,
                    },
                );
                thread::sleep(Duration::from_millis(120));
            }
        });

        let tree = build_tree(&scan_path, &progress);
        done.store(true, Ordering::Relaxed);
        let _ = emitter.join();

        let files = progress.files.load(Ordering::Relaxed);
        let bytes = progress.bytes.load(Ordering::Relaxed);
        let inaccessible = progress.inaccessible.load(Ordering::Relaxed);

        // Final progress event.
        let _ = app_for_thread.emit(
            "scan-progress",
            ScanProgressEvent { files, bytes, inaccessible, done: true },
        );

        (tree, files, bytes, inaccessible)
    })
    .await
    .map_err(|e| format!("scan task failed: {e}"))?;

    let (tree, item_count, total_bytes, inaccessible) = summary;
    let tree = tree.ok_or_else(|| "Could not read the selected path".to_string())?;

    let summary = ScanSummary {
        root_path: root_path.to_string_lossy().into_owned(),
        total_bytes,
        item_count,
        inaccessible,
        drive_total,
        drive_free,
    };

    let mut guard = state.lock().map_err(|_| "state poisoned".to_string())?;
    guard.root_path = Some(root_path);
    guard.root = Some(tree);
    guard.summary = Some(summary.clone());

    Ok(summary)
}
```

- [ ] **Step 3: Register state and command in lib.rs**

In `src-tauri/src/lib.rs`, ensure the module declarations exist and the builder manages state + registers `scan`. The `run()` should look like:
```rust
mod model;
mod categories;
mod scan;
mod drives;
mod queries;
mod commands;

use commands::SharedScan;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(SharedScan::default())
        .invoke_handler(tauri::generate_handler![
            commands::scan,
            commands::get_children,
            commands::get_treemap,
            commands::get_largest_files,
            commands::get_type_breakdown,
            commands::list_drives,
            commands::open_in_explorer,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
```
(The `get_*`, `list_drives`, `open_in_explorer` commands are added in Tasks 4–5; if compiling Task 3 alone, temporarily register only `commands::scan` and add the rest as you implement them. `drives` and `queries` modules are added in Tasks 4–5 — add their `mod` lines then too.)

For Task 3 to compile now, also create a minimal `src-tauri/src/drives.rs` with just the helper used by `scan`:
```rust
use std::path::Path;

/// (total, free) bytes for the volume containing `path`. Zeros if unknown.
pub fn space_for_path(path: &Path) -> (u64, u64) {
    use sysinfo::Disks;
    let disks = Disks::new_with_refreshed_list();
    let mut best: Option<(usize, u64, u64)> = None; // (mount_len, total, free)
    let p = path.to_string_lossy().to_ascii_lowercase();
    for d in &disks {
        let mount = d.mount_point().to_string_lossy().to_ascii_lowercase();
        if p.starts_with(&mount) {
            let len = mount.len();
            if best.map_or(true, |(bl, _, _)| len > bl) {
                best = Some((len, d.total_space(), d.available_space()));
            }
        }
    }
    best.map(|(_, t, f)| (t, f)).unwrap_or((0, 0))
}
```
Add `tauri-plugin-dialog` now too (used in `run()`): in `Cargo.toml` `[dependencies]`:
```toml
tauri-plugin-dialog = "2"
```

- [ ] **Step 4: Verify it compiles**

```bash
cd src-tauri && cargo build
```
Expected: compiles. (Unused-warnings for not-yet-registered commands are fine if you temporarily trimmed the handler list.)

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "feat: scan command with managed state and progress events"
```

---

## Task 4: Query commands over the tree (with tests)

**Files:**
- Create: `src-tauri/src/queries.rs`
- Modify: `src-tauri/src/commands.rs` (add query commands)
- Modify: `src-tauri/src/lib.rs` (`mod queries;`, register commands)

- [ ] **Step 1: Write queries module with failing tests**

Create `src-tauri/src/queries.rs`:
```rust
//! Pure read queries over a scanned FileNode tree.

use std::path::{Path, PathBuf};

use crate::categories::categorize;
use crate::model::{CategoryUsage, FileView, NodeView, TreemapItem};

/// Descend from `root` (located at `root_path`) to the node at `target`.
/// Returns the node and its absolute path. `target == root_path` returns root.
pub fn find_node<'a>(
    root: &'a crate::model::FileNode,
    root_path: &Path,
    target: &Path,
) -> Option<(&'a crate::model::FileNode, PathBuf)> {
    let rel = target.strip_prefix(root_path).ok()?;
    let mut node = root;
    let mut path = root_path.to_path_buf();
    for comp in rel.components() {
        let name = comp.as_os_str().to_string_lossy();
        let next = node.children.iter().find(|c| c.name == name)?;
        node = next;
        path.push(comp);
    }
    Some((node, path))
}

/// Direct children of `node`, largest-first, as NodeView rows.
pub fn children_of(node: &crate::model::FileNode, node_path: &Path) -> Vec<NodeView> {
    node.children
        .iter()
        .map(|c| NodeView {
            name: c.name.clone(),
            path: node_path.join(&c.name).to_string_lossy().into_owned(),
            size: c.size,
            is_dir: c.is_dir,
            child_count: c.children.len(),
        })
        .collect()
}

/// Treemap rectangles for `node` (its direct children).
pub fn treemap_of(node: &crate::model::FileNode, node_path: &Path) -> Vec<TreemapItem> {
    node.children
        .iter()
        .map(|c| TreemapItem {
            name: c.name.clone(),
            path: node_path.join(&c.name).to_string_lossy().into_owned(),
            size: c.size,
            is_dir: c.is_dir,
        })
        .collect()
}

/// Top-`limit` largest files anywhere under `node`.
pub fn largest_files(node: &crate::model::FileNode, node_path: &Path, limit: usize) -> Vec<FileView> {
    let mut acc: Vec<FileView> = Vec::new();
    collect_files(node, node_path, &mut acc);
    acc.sort_unstable_by(|a, b| b.size.cmp(&a.size));
    acc.truncate(limit);
    acc
}

fn collect_files(node: &crate::model::FileNode, path: &Path, acc: &mut Vec<FileView>) {
    if node.is_dir {
        for c in &node.children {
            collect_files(c, &path.join(&c.name), acc);
        }
    } else {
        acc.push(FileView {
            name: node.name.clone(),
            path: path.to_string_lossy().into_owned(),
            size: node.size,
        });
    }
}

/// Usage grouped by category, largest-first.
pub fn type_breakdown(node: &crate::model::FileNode) -> Vec<CategoryUsage> {
    use std::collections::HashMap;
    let mut map: HashMap<&'static str, (u64, u64)> = HashMap::new();
    accumulate(node, &mut map);
    let mut out: Vec<CategoryUsage> = map
        .into_iter()
        .map(|(category, (bytes, count))| CategoryUsage {
            category: category.to_string(),
            bytes,
            count,
        })
        .collect();
    out.sort_unstable_by(|a, b| b.bytes.cmp(&a.bytes));
    out
}

fn accumulate(node: &crate::model::FileNode, map: &mut std::collections::HashMap<&'static str, (u64, u64)>) {
    if node.is_dir {
        for c in &node.children {
            accumulate(c, map);
        }
    } else {
        let ext = Path::new(&node.name)
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default();
        let cat = categorize(&ext);
        let entry = map.entry(cat).or_insert((0, 0));
        entry.0 += node.size;
        entry.1 += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileNode;

    fn file(name: &str, size: u64) -> FileNode {
        FileNode { name: name.into(), size, is_dir: false, children: vec![] }
    }
    fn dir(name: &str, children: Vec<FileNode>) -> FileNode {
        let size = children.iter().map(|c| c.size).sum();
        FileNode { name: name.into(), size, is_dir: true, children }
    }

    fn fixture() -> FileNode {
        dir("root", vec![
            file("movie.mp4", 1000),
            dir("docs", vec![file("a.pdf", 200), file("b.pdf", 50)]),
            file("song.mp3", 300),
        ])
    }

    #[test]
    fn largest_files_returns_top_n_sorted() {
        let root = fixture();
        let got = largest_files(&root, Path::new("C:/root"), 2);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].name, "movie.mp4");
        assert_eq!(got[0].size, 1000);
        assert_eq!(got[1].name, "song.mp3");
        assert!(got[0].path.replace('\\', "/").ends_with("root/movie.mp4"));
    }

    #[test]
    fn type_breakdown_groups_by_category() {
        let root = fixture();
        let got = type_breakdown(&root);
        let video = got.iter().find(|c| c.category == "Video").unwrap();
        let docs = got.iter().find(|c| c.category == "Documents").unwrap();
        assert_eq!(video.bytes, 1000);
        assert_eq!(video.count, 1);
        assert_eq!(docs.bytes, 250);
        assert_eq!(docs.count, 2);
        // sorted largest-first
        assert_eq!(got[0].category, "Video");
    }

    #[test]
    fn find_node_descends_by_name() {
        let root = fixture();
        let (node, path) = find_node(&root, Path::new("C:/root"), Path::new("C:/root/docs")).unwrap();
        assert_eq!(node.name, "docs");
        assert_eq!(node.children.len(), 2);
        assert!(path.to_string_lossy().replace('\\', "/").ends_with("root/docs"));
    }
}
```

- [ ] **Step 2: Add `TreemapItem` to model.rs**

In `src-tauri/src/model.rs` add:
```rust
#[derive(Debug, Clone, Serialize)]
pub struct TreemapItem {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
}
```

- [ ] **Step 3: Run tests to verify they pass**

```bash
cd src-tauri && cargo test --lib queries
```
Expected: 3 `queries::tests` pass.

- [ ] **Step 4: Add the query commands**

Append to `src-tauri/src/commands.rs`:
```rust
use crate::model::{CategoryUsage, FileView, NodeView, TreemapItem};
use crate::queries;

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
pub fn get_largest_files(state: State<'_, SharedScan>, limit: usize) -> Result<Vec<FileView>, String> {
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
```

- [ ] **Step 5: Verify compile**

```bash
cd src-tauri && cargo build
```
Expected: compiles (register these commands in `lib.rs` handler list if not already).

- [ ] **Step 6: Commit**

```bash
git add -A && git commit -m "feat: tree query commands (children, treemap, largest, by-type)"
```

---

## Task 5: list_drives + open_in_explorer commands

**Files:**
- Modify: `src-tauri/src/drives.rs` (add `list_drives` helper)
- Modify: `src-tauri/src/commands.rs` (add the two commands)

- [ ] **Step 1: Add the drive-list helper**

Append to `src-tauri/src/drives.rs`:
```rust
use serde::Serialize;

#[derive(Clone, Serialize)]
pub struct DriveInfo {
    pub name: String,   // mount point, e.g. "C:\\"
    pub total: u64,
    pub free: u64,
}

pub fn list() -> Vec<DriveInfo> {
    use sysinfo::Disks;
    let disks = Disks::new_with_refreshed_list();
    let mut out: Vec<DriveInfo> = disks
        .iter()
        .map(|d| DriveInfo {
            name: d.mount_point().to_string_lossy().into_owned(),
            total: d.total_space(),
            free: d.available_space(),
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}
```

- [ ] **Step 2: Add the commands**

Append to `src-tauri/src/commands.rs`:
```rust
#[tauri::command]
pub fn list_drives() -> Vec<crate::drives::DriveInfo> {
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
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        let _ = is_dir;
        Command::new("xdg-open").arg(&path).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }
}
```

- [ ] **Step 3: Verify compile and that the full handler list is registered**

Confirm `lib.rs` `generate_handler!` lists all 7 commands (scan, get_children, get_treemap, get_largest_files, get_type_breakdown, list_drives, open_in_explorer).
```bash
cd src-tauri && cargo build
```
Expected: compiles with no errors.

- [ ] **Step 4: Commit**

```bash
git add -A && git commit -m "feat: list_drives and open_in_explorer commands"
```

---

## Task 6: Frontend — layout, drive/folder picker, scan + progress

**Files:**
- Modify: `index.html`, `src/styles.css`
- Create: `src/format.ts`, `src/api.ts`, `src/state.ts`
- Modify: `src/main.ts`
- Modify: `src-tauri/capabilities/default.json` (allow dialog)

- [ ] **Step 1: Allow the dialog plugin in capabilities**

In `src-tauri/capabilities/default.json`, ensure the `permissions` array includes:
```json
"dialog:allow-open"
```
(Keep existing `core:default` and any `opener` permissions already present.)

- [ ] **Step 2: Add formatting helper**

Create `src/format.ts`:
```ts
export function humanSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB", "PB"];
  let v = bytes / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v >= 100 ? 0 : 1)} ${units[i]}`;
}

export function percent(part: number, whole: number): number {
  return whole > 0 ? (part / whole) * 100 : 0;
}
```

- [ ] **Step 3: Add typed API wrappers**

Create `src/api.ts`:
```ts
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface DriveInfo { name: string; total: number; free: number; }
export interface ScanSummary {
  root_path: string; total_bytes: number; item_count: number;
  inaccessible: number; drive_total: number; drive_free: number;
}
export interface NodeView {
  name: string; path: string; size: number; is_dir: boolean; child_count: number;
}
export interface TreemapItem { name: string; path: string; size: number; is_dir: boolean; }
export interface FileView { name: string; path: string; size: number; }
export interface CategoryUsage { category: string; bytes: number; count: number; }
export interface ScanProgress { files: number; bytes: number; inaccessible: number; done: boolean; }

export const listDrives = () => invoke<DriveInfo[]>("list_drives");
export const scan = (path: string) => invoke<ScanSummary>("scan", { path });
export const getChildren = (path: string) => invoke<NodeView[]>("get_children", { path });
export const getTreemap = (path: string) => invoke<TreemapItem[]>("get_treemap", { path });
export const getLargestFiles = (limit: number) => invoke<FileView[]>("get_largest_files", { limit });
export const getTypeBreakdown = () => invoke<CategoryUsage[]>("get_type_breakdown");
export const openInExplorer = (path: string) => invoke<void>("open_in_explorer", { path });

export function onScanProgress(cb: (p: ScanProgress) => void): Promise<UnlistenFn> {
  return listen<ScanProgress>("scan-progress", (e) => cb(e.payload));
}
```

- [ ] **Step 4: App state**

Create `src/state.ts`:
```ts
import type { ScanSummary } from "./api";

export const app = {
  summary: null as ScanSummary | null,
  currentPath: "" as string, // folder currently shown in tree/treemap
};
```

- [ ] **Step 5: Layout HTML**

Replace `index.html` body content with:
```html
<body>
  <div id="app">
    <aside id="sidebar">
      <h1>Storage Analyzer</h1>
      <label>Drive</label>
      <select id="drive-select"></select>
      <button id="pick-folder">Choose folder…</button>
      <button id="scan-btn">Scan</button>
      <div id="progress" hidden>
        <div class="bar"><div id="bar-fill"></div></div>
        <div id="progress-text"></div>
      </div>
      <div id="summary"></div>
    </aside>
    <main id="content">
      <nav id="breadcrumb"></nav>
      <section id="tree-panel"><div id="tree"></div></section>
      <section id="treemap-panel"><canvas id="treemap"></canvas></section>
      <section id="extras">
        <div class="tabs">
          <button data-tab="largest" class="active">Largest files</button>
          <button data-tab="bytype">By type</button>
        </div>
        <div id="tab-largest" class="tabpane"></div>
        <div id="tab-bytype" class="tabpane" hidden></div>
      </section>
    </main>
  </div>
  <script type="module" src="/src/main.ts"></script>
</body>
```

- [ ] **Step 6: Styles**

Replace `src/styles.css` with a dark, grid-based layout:
```css
:root { --bg:#1e1e2e; --panel:#262638; --accent:#7c6cff; --text:#e6e6f0; --muted:#9a9ab0; }
* { box-sizing: border-box; }
body { margin:0; font-family: system-ui, sans-serif; background:var(--bg); color:var(--text); }
#app { display:grid; grid-template-columns: 260px 1fr; height:100vh; }
#sidebar { background:var(--panel); padding:16px; display:flex; flex-direction:column; gap:10px; }
#sidebar h1 { font-size:18px; margin:0 0 8px; }
#sidebar label { font-size:12px; color:var(--muted); }
select, button { padding:8px; border-radius:8px; border:1px solid #3a3a52; background:#2f2f44; color:var(--text); cursor:pointer; }
#scan-btn { background:var(--accent); border:none; font-weight:600; }
.bar { height:8px; background:#3a3a52; border-radius:4px; overflow:hidden; }
#bar-fill { height:100%; width:0; background:var(--accent); transition:width .1s; }
#progress-text { font-size:12px; color:var(--muted); margin-top:4px; }
#summary { font-size:12px; color:var(--muted); margin-top:8px; line-height:1.6; }
#content { display:grid; grid-template-rows:auto 1fr 280px auto; min-width:0; padding:12px; gap:10px; }
#breadcrumb { font-size:13px; color:var(--muted); }
#breadcrumb span { cursor:pointer; }
#breadcrumb span:hover { color:var(--text); text-decoration:underline; }
#tree-panel { overflow:auto; background:var(--panel); border-radius:10px; }
.row { display:grid; grid-template-columns: 1fr 110px; align-items:center; padding:6px 12px; cursor:pointer; position:relative; }
.row:hover { background:#2f2f44; }
.row .name { z-index:1; }
.row .size { text-align:right; color:var(--muted); z-index:1; }
.row .fill { position:absolute; left:0; top:0; bottom:0; background:rgba(124,108,255,.18); }
#treemap-panel { background:var(--panel); border-radius:10px; overflow:hidden; }
#treemap { width:100%; height:100%; display:block; }
.tabs { display:flex; gap:6px; margin-bottom:6px; }
.tabs button.active { background:var(--accent); border:none; }
.tabpane { background:var(--panel); border-radius:10px; padding:8px; max-height:200px; overflow:auto; }
```

- [ ] **Step 7: Wire main.ts (drives, folder pick, scan, progress)**

Replace `src/main.ts`:
```ts
import { open } from "@tauri-apps/plugin-dialog";
import * as api from "./api";
import { app } from "./state";
import { humanSize } from "./format";
import { renderTree } from "./views/tree";
import { renderTreemap } from "./views/treemap";
import { renderLargest } from "./views/largest";
import { renderByType } from "./views/bytype";

const $ = (id: string) => document.getElementById(id)!;
let pickedFolder = "";

async function loadDrives() {
  const drives = await api.listDrives();
  const sel = $("drive-select") as HTMLSelectElement;
  sel.innerHTML = drives
    .map((d) => `<option value="${d.name}">${d.name}  (${humanSize(d.free)} free / ${humanSize(d.total)})</option>`)
    .join("");
}

$("pick-folder").addEventListener("click", async () => {
  const dir = await open({ directory: true });
  if (typeof dir === "string") {
    pickedFolder = dir;
    ($("scan-btn") as HTMLButtonElement).textContent = `Scan ${dir}`;
  }
});

$("scan-btn").addEventListener("click", async () => {
  const target = pickedFolder || ($("drive-select") as HTMLSelectElement).value;
  if (!target) return;
  await runScan(target);
});

async function runScan(target: string) {
  const prog = $("progress");
  prog.hidden = false;
  const fill = $("bar-fill");
  fill.style.width = "30%"; // indeterminate-ish; bytes vs drive used later
  const unlisten = await api.onScanProgress((p) => {
    $("progress-text").textContent =
      `${p.files.toLocaleString()} files · ${humanSize(p.bytes)}` +
      (p.inaccessible ? ` · ${p.inaccessible} skipped` : "");
    if (app.summary?.drive_total) {
      fill.style.width = `${Math.min(100, (p.bytes / app.summary.drive_total) * 100)}%`;
    }
  });
  try {
    const summary = await api.scan(target);
    app.summary = summary;
    app.currentPath = summary.root_path;
    fill.style.width = "100%";
    $("summary").innerHTML =
      `Scanned: <b>${humanSize(summary.total_bytes)}</b><br>` +
      `${summary.item_count.toLocaleString()} files<br>` +
      (summary.inaccessible ? `${summary.inaccessible} folders inaccessible<br>` : "") +
      `Drive: ${humanSize(summary.drive_free)} free / ${humanSize(summary.drive_total)}`;
    await refreshViews();
  } catch (e) {
    $("progress-text").textContent = `Error: ${e}`;
  } finally {
    unlisten();
    setTimeout(() => (prog.hidden = true), 600);
  }
}

export async function navigateTo(path: string) {
  app.currentPath = path;
  await refreshViews();
}

async function refreshViews() {
  renderBreadcrumb();
  const [children, treemap] = await Promise.all([
    api.getChildren(app.currentPath),
    api.getTreemap(app.currentPath),
  ]);
  renderTree(children);
  renderTreemap(treemap);
  renderLargest(await api.getLargestFiles(50));
  renderByType(await api.getTypeBreakdown());
}

function renderBreadcrumb() {
  const root = app.summary?.root_path ?? "";
  const el = $("breadcrumb");
  if (!app.currentPath) { el.textContent = ""; return; }
  const rel = app.currentPath.slice(root.length).split(/[\\/]/).filter(Boolean);
  let acc = root;
  const parts = [`<span data-path="${root}">${root}</span>`];
  for (const seg of rel) {
    acc = `${acc}\\${seg}`;
    parts.push(`<span data-path="${acc}">${seg}</span>`);
  }
  el.innerHTML = parts.join(" › ");
  el.querySelectorAll<HTMLElement>("span").forEach((s) =>
    s.addEventListener("click", () => navigateTo(s.dataset.path!))
  );
}

// tab switching
document.querySelectorAll<HTMLElement>(".tabs button").forEach((b) =>
  b.addEventListener("click", () => {
    document.querySelectorAll(".tabs button").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    const tab = b.dataset.tab;
    $("tab-largest").hidden = tab !== "largest";
    $("tab-bytype").hidden = tab !== "bytype";
  })
);

loadDrives();
```

- [ ] **Step 8: Create stub view modules so it compiles**

Create `src/views/tree.ts`, `src/views/treemap.ts`, `src/views/largest.ts`, `src/views/bytype.ts` each with a no-op export to be filled in next tasks:
```ts
// tree.ts
import type { NodeView } from "../api";
export function renderTree(_children: NodeView[]) {}
```
```ts
// treemap.ts
import type { TreemapItem } from "../api";
export function renderTreemap(_items: TreemapItem[]) {}
```
```ts
// largest.ts
import type { FileView } from "../api";
export function renderLargest(_files: FileView[]) {}
```
```ts
// bytype.ts
import type { CategoryUsage } from "../api";
export function renderByType(_cats: CategoryUsage[]) {}
```

- [ ] **Step 9: Run the app and verify scan + progress**

```bash
npm run tauri dev
```
Expected: window shows the sidebar with drives populated. Pick a small folder (e.g. the project's `src/`), click Scan, see the progress text update and a summary appear (panels still empty — filled next).

- [ ] **Step 10: Commit**

```bash
git add -A && git commit -m "feat: frontend layout, drive/folder picker, scan + progress"
```

---

## Task 7: Frontend — sortable folder tree with size bars

**Files:** Modify `src/views/tree.ts`

- [ ] **Step 1: Implement the tree view**

Replace `src/views/tree.ts`:
```ts
import type { NodeView } from "../api";
import { humanSize, percent } from "../format";
import { navigateTo } from "../main";
import { openInExplorer } from "../api";

export function renderTree(children: NodeView[]) {
  const host = document.getElementById("tree")!;
  host.innerHTML = "";
  const max = children.reduce((m, c) => Math.max(m, c.size), 0);

  for (const c of children) {
    const row = document.createElement("div");
    row.className = "row";
    row.innerHTML =
      `<div class="fill" style="width:${percent(c.size, max)}%"></div>` +
      `<div class="name">${c.is_dir ? "📁" : "📄"} ${escapeHtml(c.name)}</div>` +
      `<div class="size">${humanSize(c.size)}</div>`;
    if (c.is_dir && c.child_count > 0) {
      row.addEventListener("click", () => navigateTo(c.path));
    }
    row.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      openInExplorer(c.path);
    });
    host.appendChild(row);
  }
  if (children.length === 0) {
    host.innerHTML = `<div class="row"><div class="name">(empty folder)</div></div>`;
  }
}

function escapeHtml(s: string): string {
  return s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]!));
}
```

- [ ] **Step 2: Run and verify drilldown + size bars**

```bash
npm run tauri dev
```
Expected: after scanning, the tree lists children largest-first with translucent size bars; clicking a folder drills in (breadcrumb updates); right-click opens Explorer at that item.

- [ ] **Step 3: Commit**

```bash
git add -A && git commit -m "feat: sortable folder tree with size bars and drilldown"
```

---

## Task 8: Frontend — squarified treemap on canvas

**Files:** Modify `src/views/treemap.ts`

- [ ] **Step 1: Implement the squarified treemap**

Replace the entire contents of `src/views/treemap.ts` with:
```ts
import type { TreemapItem } from "../api";
import { humanSize } from "../format";
import { openInExplorer } from "../api";
import { navigateTo } from "../main";

interface Rect { x: number; y: number; w: number; h: number; item: TreemapItem; }
let layout: Rect[] = [];
let canvas: HTMLCanvasElement;

const PALETTE = ["#7c6cff", "#ff6c8c", "#6cffb0", "#ffd16c", "#6cc6ff", "#c66cff", "#ff9a6c"];

export function renderTreemap(items: TreemapItem[]) {
  canvas = document.getElementById("treemap") as HTMLCanvasElement;
  const rect = canvas.getBoundingClientRect();
  const dpr = window.devicePixelRatio || 1;
  canvas.width = Math.max(1, Math.floor(rect.width * dpr));
  canvas.height = Math.max(1, Math.floor(rect.height * dpr));
  const ctx = canvas.getContext("2d")!;
  ctx.scale(dpr, dpr);
  ctx.clearRect(0, 0, rect.width, rect.height);

  const data = items.filter((i) => i.size > 0);
  layout = squarify(data, { x: 0, y: 0, w: rect.width, h: rect.height });

  layout.forEach((r, i) => {
    ctx.fillStyle = PALETTE[i % PALETTE.length];
    ctx.fillRect(r.x, r.y, r.w, r.h);
    ctx.strokeStyle = "rgba(0,0,0,.35)";
    ctx.strokeRect(r.x, r.y, r.w, r.h);
    if (r.w > 46 && r.h > 18) {
      ctx.fillStyle = "rgba(0,0,0,.8)";
      ctx.font = "11px system-ui";
      ctx.fillText(clip(r.item.name, r.w), r.x + 4, r.y + 13, r.w - 6);
      if (r.h > 32) ctx.fillText(humanSize(r.item.size), r.x + 4, r.y + 26, r.w - 6);
    }
  });

  canvas.onclick = (e) => {
    const hit = hitTest(e);
    if (hit?.item.is_dir) navigateTo(hit.item.path);
  };
  canvas.oncontextmenu = (e) => {
    e.preventDefault();
    const hit = hitTest(e);
    if (hit) openInExplorer(hit.item.path);
  };
  canvas.title = "";
  canvas.onmousemove = (e) => {
    const hit = hitTest(e);
    canvas.title = hit ? `${hit.item.name} — ${humanSize(hit.item.size)}` : "";
  };
}

function hitTest(e: MouseEvent): Rect | undefined {
  const b = canvas.getBoundingClientRect();
  const x = e.clientX - b.left, y = e.clientY - b.top;
  return layout.find((r) => x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h);
}

function clip(s: string, w: number): string {
  const max = Math.floor(w / 7);
  return s.length > max ? s.slice(0, Math.max(1, max - 1)) + "…" : s;
}

// Squarified treemap (Bruls, Huizing, van Wijk). Lays items into `space`.
function squarify(items: TreemapItem[], space: { x: number; y: number; w: number; h: number }): Rect[] {
  const total = items.reduce((s, i) => s + i.size, 0);
  if (total <= 0 || items.length === 0) return [];
  const area = space.w * space.h;
  // scaled areas
  const scaled = items.map((item) => ({ item, area: (item.size / total) * area }));
  const out: Rect[] = [];
  let { x, y, w, h } = space;
  let row: typeof scaled = [];

  const worst = (r: typeof scaled, side: number) => {
    const sum = r.reduce((s, e) => s + e.area, 0);
    const max = Math.max(...r.map((e) => e.area));
    const min = Math.min(...r.map((e) => e.area));
    const s2 = sum * sum;
    const side2 = side * side;
    return Math.max((side2 * max) / s2, s2 / (side2 * min));
  };

  let i = 0;
  while (i < scaled.length) {
    const side = Math.min(w, h);
    const next = scaled[i];
    if (row.length === 0 || worst([...row, next], side) <= worst(row, side)) {
      row.push(next);
      i++;
    } else {
      ({ x, y, w, h } = layoutRow(row, { x, y, w, h }, out));
      row = [];
    }
  }
  if (row.length) layoutRow(row, { x, y, w, h }, out);
  return out;
}

function layoutRow(
  row: { item: TreemapItem; area: number }[],
  space: { x: number; y: number; w: number; h: number },
  out: Rect[]
): { x: number; y: number; w: number; h: number } {
  const sum = row.reduce((s, e) => s + e.area, 0);
  const { x, y, w, h } = space;
  if (w >= h) {
    const rw = sum / h; // column width
    let oy = y;
    for (const e of row) {
      const rh = e.area / rw;
      out.push({ x, y: oy, w: rw, h: rh, item: e.item });
      oy += rh;
    }
    return { x: x + rw, y, w: w - rw, h };
  } else {
    const rh = sum / w; // row height
    let ox = x;
    for (const e of row) {
      const rw = e.area / rh;
      out.push({ x: ox, y, w: rw, h: rh, item: e.item });
      ox += rw;
    }
    return { x, y: y + rh, w, h: h - rh };
  }
}
```

- [ ] **Step 2: Run and verify the treemap**

```bash
npm run tauri dev
```
Expected: after scanning, the treemap panel shows proportional rectangles for the current folder; labels on big rects; hover shows a tooltip; click a folder rect drills in; right-click opens Explorer.

- [ ] **Step 3: Commit**

```bash
git add -A && git commit -m "feat: squarified treemap canvas with drilldown"
```

---

## Task 9: Frontend — largest files list + by-type breakdown

**Files:** Modify `src/views/largest.ts`, `src/views/bytype.ts`

- [ ] **Step 1: Implement largest-files list**

Replace `src/views/largest.ts`:
```ts
import type { FileView } from "../api";
import { humanSize } from "../format";
import { openInExplorer } from "../api";

export function renderLargest(files: FileView[]) {
  const host = document.getElementById("tab-largest")!;
  if (files.length === 0) { host.innerHTML = "<div class='row'>No files</div>"; return; }
  host.innerHTML = files
    .map(
      (f) =>
        `<div class="row" data-path="${escapeAttr(f.path)}">` +
        `<div class="name">📄 ${escapeHtml(f.name)}</div>` +
        `<div class="size">${humanSize(f.size)}</div></div>`
    )
    .join("");
  host.querySelectorAll<HTMLElement>(".row").forEach((r) =>
    r.addEventListener("contextmenu", (e) => { e.preventDefault(); openInExplorer(r.dataset.path!); })
  );
}

function escapeHtml(s: string) { return s.replace(/[&<>"]/g, (c) => ({ "&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;" }[c]!)); }
function escapeAttr(s: string) { return s.replace(/"/g, "&quot;"); }
```

- [ ] **Step 2: Implement by-type breakdown**

Replace `src/views/bytype.ts`:
```ts
import type { CategoryUsage } from "../api";
import { humanSize, percent } from "../format";

export function renderByType(cats: CategoryUsage[]) {
  const host = document.getElementById("tab-bytype")!;
  const total = cats.reduce((s, c) => s + c.bytes, 0);
  if (total === 0) { host.innerHTML = "<div class='row'>No files</div>"; return; }
  host.innerHTML = cats
    .map(
      (c) =>
        `<div class="row"><div class="fill" style="width:${percent(c.bytes, total)}%"></div>` +
        `<div class="name">${c.category} · ${c.count.toLocaleString()} files</div>` +
        `<div class="size">${humanSize(c.bytes)}</div></div>`
    )
    .join("");
}
```

- [ ] **Step 3: Run and verify both tabs**

```bash
npm run tauri dev
```
Expected: "Largest files" tab lists the biggest files (right-click → Explorer); "By type" tab shows categories with bars and totals, largest-first.

- [ ] **Step 4: Commit**

```bash
git add -A && git commit -m "feat: largest-files list and by-type breakdown"
```

---

## Task 10: Polish — empty/error states, resize, large-folder check

**Files:** Modify `src/main.ts`, `src/views/treemap.ts`

- [ ] **Step 1: Redraw treemap on window resize**

In `src/main.ts`, after `loadDrives();` add:
```ts
let resizeTimer: number | undefined;
window.addEventListener("resize", () => {
  window.clearTimeout(resizeTimer);
  resizeTimer = window.setTimeout(() => {
    if (app.currentPath) api.getTreemap(app.currentPath).then(renderTreemap);
  }, 150);
});
```

- [ ] **Step 2: Guard pre-scan state**

In `src/main.ts` `scan-btn` handler, before scanning, if no `target` show a hint:
```ts
if (!target) { document.getElementById("summary")!.textContent = "Pick a drive or folder first."; return; }
```

- [ ] **Step 3: Disable Scan button while scanning**

Wrap `runScan` body: set `($("scan-btn") as HTMLButtonElement).disabled = true;` at start and re-enable in the `finally` block.

- [ ] **Step 4: Manual verification on a large folder**

```bash
npm run tauri dev
```
Checklist (verify each, by observation):
- Scan a large folder (e.g. a drive root or `C:\Users\<you>\Downloads`). Progress updates live; UI stays responsive.
- Summary shows scanned bytes, file count, inaccessible count, drive free/total.
- Tree drilldown + breadcrumb navigation works to several levels and back.
- Treemap matches the tree's largest items and redraws on resize.
- Largest-files and By-type tabs populate.
- Right-click → Explorer opens the correct location for a folder and selects a file.
- Symlinks/junctions are not double-counted (scanned total is plausible).

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "polish: resize handling, pre-scan guards, scan-button state"
```

---

## Task 11: Final verification + README

**Files:** Create `README.md`

- [ ] **Step 1: Run the full Rust test suite**

```bash
cd src-tauri && cargo test
```
Expected: all tests pass (`categories`, `scan`, `queries`).

- [ ] **Step 2: Production build smoke test**

```bash
npm run tauri build
```
Expected: builds an installer/exe without errors. (First build is slow.) If signing/bundle errors occur unrelated to our code, note them; a successful compile + bundle of the exe is the bar.

- [ ] **Step 3: Write README**

Create `README.md` documenting: what the app does, prerequisites (Rust, Node, WebView2), `npm install`, `npm run tauri dev`, `npm run tauri build`, and a short architecture note pointing at the spec.

- [ ] **Step 4: Commit**

```bash
git add -A && git commit -m "docs: add README; final verification pass"
```

---

## Self-Review Notes

- **Spec coverage:** drive picker (Task 5/6), user-picked folder (Task 6), scan + progress (Tasks 2–3, 6), sortable tree (Task 7), treemap (Task 8), largest files (Task 4/9), by-type (Task 4/9), open in Explorer (Task 5/7/8/9), symlink skip + inaccessible counting (Task 2), drive total/free (Task 3/5). All covered.
- **No duplicate finder** — correctly absent (out of scope).
- **Type consistency:** command names match between `api.ts` and `commands.rs` (`get_children`, `get_treemap`, `get_largest_files`, `get_type_breakdown`, `list_drives`, `open_in_explorer`, `scan`); serde field names are snake_case on both sides; `TreemapItem`/`NodeView`/`FileView`/`CategoryUsage`/`ScanSummary` fields match the TS interfaces.
- **Known watch-points during execution:** (a) `capabilities/default.json` permission string for the dialog plugin may differ by plugin version — if `dialog:allow-open` is rejected, check the plugin's generated permissions. (b) The vanilla-ts template may register `tauri-plugin-opener`; keep it. (c) `explorer.exe` returns exit code 1 even on success — we use `spawn()` and ignore status.
