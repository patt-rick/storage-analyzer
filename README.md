# Storage Analyzer

A small cross-platform desktop app (Rust + Tauri 2) that scans a drive or folder
and shows what's taking up space, so you can find large items and jump straight to
them in your file manager.

## Features

- **Pick a drive or folder** and scan it (parallel, with a live progress bar).
- **Folder tree** — sortable, largest-first, with size bars; drill in by clicking.
- **Treemap** — proportional rectangles for the current folder; click to drill in.
- **Largest files** — the biggest individual files anywhere in the scan.
- **By type** — usage grouped into categories (Video, Images, Documents, …).
- **Open in Explorer** — right-click any item to reveal it in your file manager.

Symlinks/junctions are not followed (no cycles or double-counting), and folders
that can't be read are skipped and counted rather than failing the scan.

## Prerequisites

- [Rust](https://rustup.rs/) (stable) and Cargo
- [Node.js](https://nodejs.org/) 18+ and npm
- On Windows: **WebView2** runtime (preinstalled on Windows 10/11) and the MSVC
  build tools.

## Develop

```bash
npm install
npm run tauri dev
```

## Build a release binary

```bash
npm run tauri build
```

The installer/executable is emitted under `src-tauri/target/release/`.

## Tests

Rust unit tests cover size aggregation, the extension→category mapping, and
largest-files selection:

```bash
cd src-tauri && cargo test
```

## Architecture

The Rust backend scans into an in-memory nested size tree held in Tauri managed
state; the frontend (vanilla TypeScript) drives the scan and then issues lazy
query commands (`get_children`, `get_treemap`, `get_largest_files`,
`get_type_breakdown`) against that tree. Scanning is parallel (`rayon`) with
lock-free atomic progress counters emitted as `scan-progress` events.

See the design spec and implementation plan under `docs/superpowers/` for details.
```
src-tauri/src/
  model.rs       serde data types
  categories.rs  extension -> category mapping
  scan.rs        parallel recursive tree builder
  queries.rs     read queries over the tree
  commands.rs    Tauri commands + managed state
  drives.rs      drive enumeration / free-space (sysinfo)
src/
  api.ts         typed invoke() wrappers + event listeners
  main.ts        bootstrap and wiring
  views/         tree, treemap, largest, bytype panels
```
