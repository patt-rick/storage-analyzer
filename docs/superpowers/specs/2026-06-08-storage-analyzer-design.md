# Storage Analyzer — Design

**Date:** 2026-06-08
**Status:** Approved, ready for implementation planning

## Purpose

A simple Rust + Tauri desktop application that analyzes the storage of a PC and
shows the user what is taking up space. The user picks a drive or folder, the app
scans it, and presents the results so the user can find large items and navigate
to their location in File Explorer to act on them.

## Scope

In scope:
- Scan a user-picked drive or folder.
- Folder-size tree view (sortable, largest-first, with size bars).
- Treemap visualization of the current folder.
- Largest individual files list.
- Usage breakdown by file type / category.
- Reveal any item in Windows File Explorer.

Out of scope:
- Duplicate file finder.
- Auto-scanning all drives on launch.
- File deletion / management from inside the app (the app reveals items in
  Explorer; the user acts there).

## Stack

- **Tauri 2.x** (CLI ~2.11). Desktop shell, Rust backend, webview frontend.
- **Frontend:** vanilla TypeScript + Vite. No UI framework — keeps it light and
  fast.
- **Scanning:** a `rayon`-based parallel recursive walk that builds the nested
  size tree directly, with lock-free `AtomicU64` progress counters. (Chosen over
  `jwalk` because we need a nested tree with bottom-up sizes, not a flat stream;
  recursive-with-rayon gives the same parallelism with simpler tree construction.)
- **Drive info:** [`sysinfo`](https://crates.io/crates/sysinfo) for per-drive
  total/free space.
- **Treemap:** hand-rolled squarified-treemap layout rendered to an HTML
  `<canvas>`. Canvas handles thousands of rectangles smoothly where SVG/DOM does
  not.

## Architecture

Core principle: **the backend owns the scanned data; the frontend queries it
lazily.** Serializing a full disk tree (potentially millions of nodes) across the
Tauri bridge would be large and slow. Instead the backend keeps the tree in
memory and answers targeted queries.

### Data model (Rust)

```
FileNode {
    name: String,
    size: u64,        // bytes; for dirs, aggregated bottom-up
    is_dir: bool,
    children: Vec<FileNode>,   // empty for files
}
```

The full path of a node is reconstructed by joining names from the root, or the
root path is stored alongside the tree in state. Scan results live in Tauri
managed state behind a `Mutex<Option<ScanState>>` where `ScanState` holds the
root path, the root `FileNode`, and scan metadata (inaccessible-folder count,
total scanned bytes, item count).

### Scan flow

1. Frontend calls `scan(path)`.
2. Backend walks `path` with `jwalk` (parallel), building the `FileNode` tree and
   aggregating directory sizes bottom-up.
3. During the walk the backend emits **progress events** (`scan-progress` with
   items scanned and bytes so far) so the UI shows a live progress bar.
4. On completion the tree is stored in managed state; the command returns a
   summary (root size, item count, inaccessible-folder count, drive total/free).
5. Frontend issues query commands against the stored tree.

### Tauri commands

| Command | Returns | Purpose |
|---|---|---|
| `list_drives()` | `Vec<DriveInfo { letter, total, free }>` | Populate the drive picker. |
| `scan(path)` | `ScanSummary` | Walk the path, store tree, emit progress. |
| `get_children(path)` | `Vec<NodeView>` sorted desc by size | Tree drilldown. |
| `get_treemap(path)` | `Vec<TreemapItem { name, path, size, is_dir }>` | Rectangles for current folder. |
| `get_largest_files(limit)` | `Vec<FileView>` | Flat biggest-files list. |
| `get_type_breakdown()` | `Vec<CategoryUsage { category, bytes, count }>` | Usage by category. |
| `open_in_explorer(path)` | `()` | Reveal item via `explorer /select,<path>`. |

`NodeView` / `FileView` carry the absolute path so the frontend can request
children or reveal the item without reconstructing paths itself.

### File-type categories

Extensions are mapped to categories for the breakdown:
- **Video** (mp4, mkv, mov, avi, …)
- **Audio** (mp3, flac, wav, …)
- **Images** (jpg, png, gif, webp, …)
- **Documents** (pdf, docx, xlsx, txt, …)
- **Archives** (zip, rar, 7z, tar, gz, …)
- **Code** (rs, ts, js, py, c, …)
- **Executables / Installers** (exe, msi, dll, …)
- **Other** (everything else)

The mapping is a static table; unknown extensions fall into Other.

## UI layout

- **Left panel:** drive picker (from `list_drives`, showing free/total), a "choose
  folder" button (Tauri dialog), a Scan button, and a progress bar fed by
  `scan-progress` events.
- **Center:** sortable folder tree, largest-first, each row with a name, size,
  percent-of-parent bar; clicking a folder drills in. A treemap panel for the
  current folder sits alongside/below the tree; clicking a treemap rectangle
  navigates into that folder.
- **Right / tabs:** "Largest files" list and "By type" breakdown.
- **Context action:** right-click any row or treemap rectangle → "Open in
  Explorer".

## Correctness details

- **Symlinks / junctions are not followed** — avoids cycles and double-counting.
- **Permission-denied folders are skipped and counted**, surfaced as "N folders
  inaccessible", rather than failing the whole scan.
- File size uses actual file length (`metadata.len()`).
- The summary reports both scanned bytes and the drive's OS-reported total/free
  space, so the user can see scanned-vs-whole-drive.

## Error handling

- Invalid / nonexistent scan path → command returns an error the UI shows as a
  message, no crash.
- Per-entry IO errors during the walk → entry skipped, counted toward the
  inaccessible total, scan continues.
- Query commands called before any scan → return an empty/typed "no scan yet"
  result the UI handles gracefully.

## Testing

Rust unit tests over a temporary-directory fixture for the logic most likely to
break:
- **Bottom-up size aggregation** — a known fixture tree yields the expected
  directory sizes.
- **Extension → category mapping** — representative extensions land in the right
  categories; unknown → Other.
- **Largest-files top-N selection** — returns the N biggest files in correct
  order.

Scanning IO behavior and the UI are verified by running the app against real
folders.

## Milestones

1. Scaffold Tauri 2 + vanilla-TS project; app window opens.
2. Backend: `list_drives`, `scan` with `jwalk` tree build + progress events,
   managed state.
3. Backend query commands + unit tests (aggregation, categories, largest files).
4. Frontend: drive/folder picker, scan + progress, sortable folder tree.
5. Frontend: treemap canvas panel.
6. Frontend: largest-files list, type breakdown, open-in-Explorer.
7. Polish pass: empty/error states, performance check on a large folder.
