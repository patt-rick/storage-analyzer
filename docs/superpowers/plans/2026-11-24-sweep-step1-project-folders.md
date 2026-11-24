# Sweep Step 1 — Project Folders, Safety, Delete, Clean Tab — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn storage-analyzer into Sweep v0.1: a Windows app that finds rebuildable project folders (`node_modules`, `target`, …), proves each is safe to delete, shows them in a React Clean tab, and deletes the ticked ones permanently (or as a dry run).

**Architecture:** New Rust modules sit beside the untouched Explore modules: `rules` (what is junk), `sources/project` (walker that stops at candidates), `git` + `safety` (eligibility), `size` (allocated size, hard links once), `delete`, `defaults` (pre-tick), `store` (JSON files), `sweep` (scan pipeline), `clean` (delete pipeline), `clean_cmds` (Tauri commands). Pipelines take a sink/callback so they're tested without Tauri. The frontend is replaced by React 19 with a virtualized list; the Explore UI is hidden until build step 7.

**Tech Stack:** Rust 1.96, Tauri 2, rayon, `windows` 0.62 (directory enumeration), serde; React 19, Vite 8, Vitest 5, `@tanstack/react-virtual`, Testing Library.

**Spec:** `docs/superpowers/specs/2026-11-24-sweep-design.md`. This plan is build step 1 of 7; steps 2–7 (caches, tray/background, Docker, Android, Recycle Bin, Explore port) each get their own plan.

**Deliberate deviations from the spec (all safe-side):**
- Git eligibility uses `ls-files` only: "check-ignore succeeds **or** untracked" is always true once `ls-files` is empty, so `check-ignore` adds nothing. `ls-files` uses `:(icase)` so a case-renamed folder can't hide tracked files.
- Pre-tick is computed in Rust (`defaults.rs`) so the future background toast (step 3) and the UI share one rule; Rust tests cover it.
- Hard links are counted once per scan by (volume serial, file id) from directory enumeration. A pnpm `node_modules` (has `.pnpm`) also gets a note that deleting it may free little while the pnpm store remains.
- The `Source` trait is introduced in step 2, when a second source exists.

**Added beyond the spec (from the Opus plan review):**
- A candidate with a `.git` folder or file anywhere inside it (a worktree, a deploy clone in `dist`) is never eligible. Git can't see that work from the parent repo, so the `ls-files` check alone would pass it.
- Paths are normalized (`norm`: long names, no `\\?\`, `subst` resolved) before any protection check. Tool areas (dot-folders, `AppData`, `scoop`) are protected in **every** profile under `C:\Users`, not just your own.
- `clean` takes the dry-run flag the user confirmed, and the backend uses `confirmed || settings`.
- Inherited `GIT_DIR`-style environment variables are removed before every git call.
- Each eligible row that isn't pre-ticked says why (`tickReason`).

**Conventions for every task:** run Rust commands from `src-tauri/`, frontend commands from the repo root. Windows API names below match `windows` 0.62; if the compiler reports a renamed item, fix the name, not the behaviour, and keep the tests unchanged.

---

## File map

Rust (`src-tauri/src/`):

| File | Status | Responsibility |
|---|---|---|
| `platform/mod.rs`, `platform/win.rs` | create | Attribute constants, `\\?\` paths, `is_reparse`, bulk directory listing with allocation size + file id |
| `testutil.rs` | create | Test helpers: junctions, files, git repos |
| `rules.rs` | create | Rules table, markers, never-descend names |
| `proc.rs` | create | Run a program with timeout, no console window |
| `git.rs` | create | Repo toplevel, tracked-files check, badge, last commit, cache |
| `sources/mod.rs`, `sources/project.rs` | create | `SkipSet` and the candidate walker |
| `safety.rs` | create | `assess()`: every eligibility check |
| `size.rs` | create | Allocated size, hard links once, no reparse following |
| `delete.rs` | create | `delete_tree()` |
| `model.rs` | modify | Add `Candidate`, `ScanResult`, `CleanOutcome`, `CleanItemResult`, `now_secs` |
| `defaults.rs` | create | `last_touched()`, `pre_ticked()` |
| `store.rs` | create | Settings, last scan, history under `%APPDATA%\Sweep` |
| `sweep.rs` | create | Scan pipeline with `ScanSink` |
| `clean.rs` | create | Clean pipeline |
| `clean_cmds.rs` | create | Tauri commands + `AppState` |
| `lib.rs` | modify | Register modules, state, commands |

Frontend (`src/`): `main.tsx`, `App.tsx`, `api.ts` (rewrite), `format.ts` (extend), `app.css`, `components/Titlebar.tsx`, `clean/{batch,grouping,selection}.ts`, `clean/useScan.ts`, `clean/{CleanView,CandidateList,SummaryBar,ConfirmDialog,SettingsPanel,ContextMenu}.tsx`, tests beside them, `test/setup.ts`. Old `main.ts`, `state.ts`, `styles.css`, `views/`, `assets/` are deleted.

---

### Task 0: Branch

- [ ] **Step 1: Create the work branch from the spec branch**

```bash
cd "C:/Users/Patrick Ackom/Desktop/repos/sweep"
git checkout spec/sweep
git checkout -b feat/sweep-step1
```

Expected: `Switched to a new branch 'feat/sweep-step1'`.

---

### Task 1: Rename the product and add dependencies

**Files:** Modify `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, `package.json` (name only here).

- [ ] **Step 1: Edit `src-tauri/Cargo.toml`**

Replace the `[package]` block's `name`, `description`, `authors` and the `[dependencies]` block, and add the two new sections, so the file reads:

```toml
[package]
name = "sweep"
version = "0.1.0"
description = "Find and reclaim rebuildable developer junk"
authors = ["Patrick Ackom"]
edition = "2021"

[lib]
name = "app_lib"
crate-type = ["staticlib", "cdylib", "rlib"]

[build-dependencies]
tauri-build = { version = "2", features = [] }

[dependencies]
tauri = { version = "2", features = [] }
tauri-plugin-opener = "2"
tauri-plugin-dialog = "2"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
rayon = "1"
sysinfo = "0.32"
dirs = "7"

[target.'cfg(windows)'.dependencies]
windows = { version = "0.62", features = ["Win32_Foundation", "Win32_Storage_FileSystem", "Win32_Security"] }

[dev-dependencies]
tempfile = "3"

# Keep the debug build's disk footprint small (debuginfo is the bulk of target/).
[profile.dev]
debug = 0
incremental = false
```

- [ ] **Step 2: Edit `src-tauri/tauri.conf.json`**

Set `"productName": "Sweep"`, `"identifier": "com.sweep.desktop"`, and the window `"title": "Sweep"`. Leave everything else.

- [ ] **Step 3: Edit `package.json`** — set `"name": "sweep"`. In `.github/workflows/release.yml`, replace every "Storage Analyzer" with "Sweep".

- [ ] **Step 4: Build**

Run: `cargo build` (in `src-tauri/`)
Expected: `Finished` with no errors.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/Cargo.toml src-tauri/Cargo.lock src-tauri/tauri.conf.json package.json .github/workflows/release.yml
git commit -m "chore: rename product to Sweep; add windows, dirs, tempfile"
```

---

### Task 2: Platform primitives and test helpers

**Files:** Create `src-tauri/src/platform/mod.rs`, `src-tauri/src/platform/win.rs`, `src-tauri/src/testutil.rs`; modify `src-tauri/src/lib.rs` (module lines only).

- [ ] **Step 1: Create `src-tauri/src/testutil.rs`**

```rust
//! Helpers for tests that need real NTFS junctions, files and git repos.
#![cfg(test)]

use std::fs;
use std::path::Path;
use std::process::Command;

/// Create an NTFS directory junction `link` -> `target` (no admin needed).
pub fn junction(link: &Path, target: &Path) {
    let out = Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .output()
        .expect("run mklink");
    assert!(
        out.status.success(),
        "mklink failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Write a file of `bytes` bytes, creating parent folders.
pub fn write(path: &Path, bytes: usize) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![b'x'; bytes]).unwrap();
}

/// Run git for test setup, isolated from the developer's global/system config
/// (a global excludesFile or hooksPath would otherwise break setup).
pub fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `git init` with a local identity so commits work on any machine.
pub fn git_repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "user.name", "test"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
}

pub fn commit_all(dir: &Path) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--no-verify", "-m", "c"]);
}

/// A temp dir plus its normalized (long-name, no `\\?\`) path. Use the path,
/// never `TempDir::path()`, so 8.3 short temp paths can't skew comparisons.
pub fn tmp() -> (tempfile::TempDir, std::path::PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let p = crate::sources::project::norm(t.path());
    (t, p)
}
```

(`tmp()` refers to `norm`, which Task 6 adds; until then don't call it.)

- [ ] **Step 2: Write the failing tests at the bottom of a new `src-tauri/src/platform/win.rs`**

Create the file with only this content for now:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{junction, write};

    #[test]
    fn verbatim_adds_prefix_and_backslashes() {
        let w = verbatim(Path::new("C:/a/b"));
        assert_eq!(String::from_utf16_lossy(&w[..w.len() - 1]), r"\\?\C:\a\b");
        let u = verbatim(Path::new(r"\\srv\share\x"));
        assert_eq!(String::from_utf16_lossy(&u[..u.len() - 1]), r"\\?\UNC\srv\share\x");
        let v = verbatim(Path::new(r"\\?\C:\x"));
        assert_eq!(String::from_utf16_lossy(&v[..v.len() - 1]), r"\\?\C:\x");
    }

    #[test]
    fn junction_is_reparse_dir_is_not() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("real");
        fs::create_dir(&real).unwrap();
        let link = t.path().join("link");
        junction(&link, &real);
        assert!(!is_reparse(&real).unwrap());
        assert!(is_reparse(&link).unwrap());
    }

    #[test]
    fn list_dir_reports_files_dirs_and_allocation() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("big.bin"), 100_000);
        fs::create_dir(t.path().join("sub")).unwrap();
        let (_vol, entries) = list_dir(t.path()).unwrap();
        assert_eq!(entries.len(), 2, "no . or .. entries");
        let big = entries.iter().find(|e| e.name == "big.bin").unwrap();
        assert!(big.allocation_size >= 100_000);
        assert_eq!(big.attributes & ATTR_DIRECTORY, 0);
        let sub = entries.iter().find(|e| e.name == "sub").unwrap();
        assert_ne!(sub.attributes & ATTR_DIRECTORY, 0);
    }

    #[test]
    fn hard_links_share_a_file_id() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("a"), 10_000);
        fs::hard_link(t.path().join("a"), t.path().join("b")).unwrap();
        let (_vol, entries) = list_dir(t.path()).unwrap();
        let a = entries.iter().find(|e| e.name == "a").unwrap();
        let b = entries.iter().find(|e| e.name == "b").unwrap();
        assert_eq!(a.file_id, b.file_id);
        assert_ne!(a.file_id, 0);
    }
}
```

- [ ] **Step 3: Create `src-tauri/src/platform/mod.rs` and register modules**

```rust
//! OS-specific primitives. v1 is Windows-only; macOS would add `mac.rs`.
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;
```

In `src-tauri/src/lib.rs` add after `mod model;`:

```rust
mod platform;
#[cfg(test)]
mod testutil;
```

- [ ] **Step 4: Run the tests to verify they fail**

Run: `cargo test platform::`
Expected: compile errors (`verbatim`, `is_reparse`, `list_dir` not found).

- [ ] **Step 5: Implement — put this above the tests in `platform/win.rs`**

```rust
//! Windows filesystem primitives: attributes, verbatim paths, bulk listing.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, ERROR_NO_MORE_FILES, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FileIdBothDirectoryInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

pub const ATTR_READONLY: u32 = 0x1;
pub const ATTR_DIRECTORY: u32 = 0x10;
pub const ATTR_REPARSE_POINT: u32 = 0x400;
pub const ATTR_OFFLINE: u32 = 0x1000;
pub const ATTR_RECALL_ON_OPEN: u32 = 0x0004_0000;
pub const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
/// Cloud placeholder / offline: reading would download, and size isn't local.
pub const ATTR_NOT_LOCAL: u32 = ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS;
/// `CREATE_NO_WINDOW` process creation flag.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Is `path` itself a reparse point (junction, symlink, mount point, cloud
/// placeholder)? Never follows the link.
pub fn is_reparse(path: &Path) -> io::Result<bool> {
    Ok(fs::symlink_metadata(path)?.file_attributes() & ATTR_REPARSE_POINT != 0)
}

/// NUL-terminated `\\?\` form of an absolute path (long-path safe).
pub fn verbatim(path: &Path) -> Vec<u16> {
    let bs = b'\\' as u16;
    let raw: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .map(|c| if c == b'/' as u16 { bs } else { c })
        .collect();
    let mut out: Vec<u16> = Vec::with_capacity(raw.len() + 8);
    if raw.starts_with(&[bs, bs, b'?' as u16, bs]) {
        out.extend_from_slice(&raw);
    } else if raw.starts_with(&[bs, bs]) {
        out.extend(r"\\?\UNC".encode_utf16());
        out.extend_from_slice(&raw[1..]);
    } else {
        out.extend(r"\\?\".encode_utf16());
        out.extend_from_slice(&raw);
    }
    out.push(0);
    out
}

/// One entry of a directory listing.
pub struct RawEntry {
    pub name: OsString,
    pub attributes: u32,
    /// Bytes allocated on disk (what deleting frees).
    pub allocation_size: u64,
    /// NTFS file id; equal for hard links of one file. 0 when unknown.
    pub file_id: i64,
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// List a directory in bulk without following reparse points. Returns the
/// volume serial number and the entries (no `.`/`..`).
pub fn list_dir(path: &Path) -> io::Result<(u32, Vec<RawEntry>)> {
    let wide = verbatim(path);
    let h = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map_err(io::Error::from)?;
    let h = Handle(h);

    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(h.0, &mut info) }.map_err(io::Error::from)?;

    // 64 KiB, 8-byte aligned: each FILE_ID_BOTH_DIR_INFO starts 8-aligned.
    let mut buf = vec![0u64; 8192];
    let mut out = Vec::new();
    loop {
        let r = unsafe {
            GetFileInformationByHandleEx(
                h.0,
                FileIdBothDirectoryInfo,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
            )
        };
        if let Err(e) = r {
            if e.code() == ERROR_NO_MORE_FILES.to_hresult() {
                break;
            }
            return Err(e.into());
        }
        let base = buf.as_ptr() as *const u8;
        let mut off = 0usize;
        loop {
            // SAFETY: the API wrote a chain of entries into `buf`; `off` follows
            // NextEntryOffset, which stays inside the buffer.
            let e = unsafe { &*(base.add(off) as *const FILE_ID_BOTH_DIR_INFO) };
            let len = (e.FileNameLength / 2) as usize;
            let name16 = unsafe {
                std::slice::from_raw_parts(std::ptr::addr_of!(e.FileName) as *const u16, len)
            };
            let dot = b'.' as u16;
            if name16 != [dot] && name16 != [dot, dot] {
                out.push(RawEntry {
                    name: OsString::from_wide(name16),
                    attributes: e.FileAttributes,
                    allocation_size: e.AllocationSize.max(0) as u64,
                    file_id: e.FileId,
                });
            }
            if e.NextEntryOffset == 0 {
                break;
            }
            off += e.NextEntryOffset as usize;
        }
    }
    Ok((info.dwVolumeSerialNumber, out))
}
```

- [ ] **Step 6: Run the tests to verify they pass**

Run: `cargo test platform::`
Expected: 4 passed.

- [ ] **Step 7: Commit**

```bash
git add src-tauri/src/platform src-tauri/src/testutil.rs src-tauri/src/lib.rs
git commit -m "feat: Windows fs primitives (verbatim paths, reparse check, bulk listing)"
```

---

### Task 3: Rules table

**Files:** Create `src-tauri/src/rules.rs`; add `mod rules;` to `lib.rs`.

- [ ] **Step 1: Write the failing tests (new file `src-tauri/src/rules.rs`)**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_modules_needs_package_json() {
        let r = rule_for("node_modules").unwrap();
        assert!(r.marker_present(["package.json", "src"]));
        assert!(!r.marker_present(["src", "readme.md"]));
    }

    #[test]
    fn names_and_markers_are_case_insensitive() {
        let r = rule_for("Node_Modules").unwrap();
        assert!(r.marker_present(["PACKAGE.JSON"]));
    }

    #[test]
    fn prefix_and_extension_markers() {
        assert!(rule_for(".next").unwrap().marker_present(["next.config.mjs"]));
        assert!(rule_for("dist").unwrap().marker_present(["vite.config.ts"]));
        assert!(rule_for("build").unwrap().marker_present(["settings.gradle.kts"]));
        assert!(rule_for("__pycache__").unwrap().marker_present(["app.py"]));
        assert!(!rule_for("__pycache__").unwrap().marker_present([".py", "py"]));
    }

    #[test]
    fn unknown_folder_has_no_rule() {
        assert!(rule_for("src").is_none());
        assert!(rule_for("builds").is_none());
    }

    #[test]
    fn never_descend_list() {
        assert!(never_descend("node_modules"));
        assert!(never_descend("Site-Packages"));
        assert!(never_descend("$RECYCLE.BIN"));
        assert!(!never_descend("src"));
    }
}
```

Add `mod rules;` to `lib.rs` after `mod queries;`.

- [ ] **Step 2: Run to verify failure**

Run: `cargo test rules::`
Expected: compile errors (`rule_for` not found).

- [ ] **Step 3: Implement (above the tests)**

```rust
//! Which folders are rebuildable: a folder name plus a marker file beside it.

pub enum Marker {
    /// Exact file name.
    Exact(&'static str),
    /// File name starting with this (e.g. `next.config.`).
    Prefix(&'static str),
    /// Any file with this extension (no dot), e.g. `py`.
    Ext(&'static str),
}

impl Marker {
    fn matches(&self, name: &str) -> bool {
        let l = name.to_ascii_lowercase();
        match self {
            Marker::Exact(m) => l == m.to_ascii_lowercase(),
            Marker::Prefix(p) => l.starts_with(&p.to_ascii_lowercase()),
            Marker::Ext(e) => l
                .rsplit_once('.')
                .is_some_and(|(stem, x)| !stem.is_empty() && x == *e),
        }
    }
}

pub struct Rule {
    pub folder: &'static str,
    pub markers: &'static [Marker],
}

impl Rule {
    /// Does any sibling name (entries of the candidate's parent) satisfy a marker?
    pub fn marker_present<'a>(&self, sibling_names: impl IntoIterator<Item = &'a str>) -> bool {
        sibling_names
            .into_iter()
            .any(|n| self.markers.iter().any(|m| m.matches(n)))
    }
}

const GRADLE: &[Marker] = &[
    Marker::Exact("build.gradle"),
    Marker::Exact("build.gradle.kts"),
    Marker::Prefix("settings.gradle"),
];
const PYTHON_PROJECT: &[Marker] = &[
    Marker::Exact("pyproject.toml"),
    Marker::Exact("requirements.txt"),
    Marker::Exact("setup.py"),
];

pub const RULES: &[Rule] = &[
    Rule { folder: "node_modules", markers: &[Marker::Exact("package.json")] },
    Rule { folder: ".next", markers: &[Marker::Prefix("next.config.")] },
    Rule {
        folder: "dist",
        markers: &[
            Marker::Exact("package.json"),
            Marker::Prefix("vite.config."),
            Marker::Exact("tsconfig.json"),
        ],
    },
    Rule { folder: "target", markers: &[Marker::Exact("Cargo.toml")] },
    Rule { folder: "build", markers: GRADLE },
    Rule { folder: ".gradle", markers: GRADLE },
    Rule { folder: "__pycache__", markers: &[Marker::Ext("py")] },
    Rule { folder: ".venv", markers: PYTHON_PROJECT },
    Rule { folder: "venv", markers: PYTHON_PROJECT },
];

/// Folders the walker never enters, whether or not they are candidates.
const NEVER_DESCEND: &[&str] = &[
    "node_modules",
    "site-packages",
    ".venv",
    "venv",
    "vendor",
    ".git",
    "$recycle.bin",
    "system volume information",
];

pub fn rule_for(name: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.folder.eq_ignore_ascii_case(name))
}

pub fn never_descend(name: &str) -> bool {
    NEVER_DESCEND.iter().any(|n| n.eq_ignore_ascii_case(name))
}
```

- [ ] **Step 4: Run to verify pass**

Run: `cargo test rules::`
Expected: 5 passed.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/rules.rs src-tauri/src/lib.rs
git commit -m "feat: rules table for rebuildable project folders"
```

---

### Task 4: Running helper programs

**Files:** Create `src-tauri/src/proc.rs`; add `mod proc;` to `lib.rs`.

- [ ] **Step 1: Write the failing tests (new file)**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    const NO_ARGS: [&str; 0] = [];

    #[test]
    fn captures_stdout_and_exit_code() {
        let o = run("cmd", ["/C", "echo hello"], None, &[], &[], Duration::from_secs(10)).unwrap();
        assert_eq!(o.code, Some(0));
        assert!(String::from_utf8_lossy(&o.stdout).contains("hello"));
    }

    #[test]
    fn passes_env_and_cwd_and_removes_env() {
        let t = tempfile::tempdir().unwrap();
        std::env::set_var("SWEEP_GONE", "present");
        let o = run(
            "cmd",
            ["/C", "echo %SWEEP_T%;%SWEEP_GONE% & cd"],
            Some(t.path()),
            &[("SWEEP_T", "v42")],
            &["SWEEP_GONE"],
            Duration::from_secs(10),
        )
        .unwrap();
        let s = String::from_utf8_lossy(&o.stdout).to_lowercase();
        assert!(s.contains("v42;%sweep_gone%"), "{s}");
        let dir = t.path().file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(s.contains(&dir), "cwd not applied: {s}");
    }

    #[test]
    fn missing_program_is_not_found() {
        let r = run("sweep-no-such-program-xyz", NO_ARGS, None, &[], &[], Duration::from_secs(5));
        assert!(matches!(r, Err(ProcError::NotFound)));
    }

    #[test]
    fn slow_program_times_out() {
        let r = run("ping", ["-n", "6", "127.0.0.1"], None, &[], &[], Duration::from_millis(300));
        assert!(matches!(r, Err(ProcError::TimedOut)));
    }
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test proc::`
Expected: compile errors (`run` not found).

- [ ] **Step 3: Implement (above the tests)**

```rust
//! Run a helper program: no console window, captured output, a timeout.

use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug)]
pub enum ProcError {
    NotFound,
    TimedOut,
    Io(io::Error),
}

impl std::fmt::Display for ProcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProcError::NotFound => write!(f, "program not found"),
            ProcError::TimedOut => write!(f, "timed out"),
            ProcError::Io(e) => write!(f, "{e}"),
        }
    }
}

fn drain<R: Read + Send + 'static>(r: Option<R>) -> Option<JoinHandle<Vec<u8>>> {
    let mut r = r?;
    Some(thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = r.read_to_end(&mut buf);
        buf
    }))
}

pub fn run<I, S>(
    program: &str,
    args: I,
    cwd: Option<&Path>,
    env: &[(&str, &str)],
    remove_env: &[&str],
    timeout: Duration,
) -> Result<Output, ProcError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    for k in remove_env {
        cmd.env_remove(k);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::platform::CREATE_NO_WINDOW);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(ProcError::NotFound),
        Err(e) => return Err(ProcError::Io(e)),
    };
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    // Reader threads are left to finish on their own.
                    return Err(ProcError::TimedOut);
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(ProcError::Io(e)),
        }
    };
    let join = |h: Option<JoinHandle<Vec<u8>>>| h.and_then(|h| h.join().ok()).unwrap_or_default();
    Ok(Output { code: status.code(), stdout: join(out), stderr: join(err) })
}
```

- [ ] **Step 4: Run to verify pass**

Run: `cargo test proc::`
Expected: 4 passed.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/proc.rs src-tauri/src/lib.rs
git commit -m "feat: run helper programs with timeout and no console window"
```

---

### Task 5: Git checks

**Files:** Create `src-tauri/src/git.rs`; add `mod git;` to `lib.rs`.

- [ ] **Step 1: Write the failing tests (new file)**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{commit_all, git as run_git, git_repo, write};
    use std::fs;

    #[test]
    fn tracked_dist_is_detected() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("repo");
        git_repo(&r);
        write(&r.join("dist/app.js"), 10);
        commit_all(&r);
        assert_eq!(tracks_anything(&r, "dist"), Ok(true));
    }

    #[test]
    fn ignored_dist_is_not_tracked() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("repo");
        git_repo(&r);
        fs::write(r.join(".gitignore"), "dist/\n").unwrap();
        commit_all(&r);
        write(&r.join("dist/app.js"), 10);
        assert_eq!(tracks_anything(&r, "dist"), Ok(false));
    }

    #[test]
    fn force_added_file_under_ignored_folder_is_detected() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("repo");
        git_repo(&r);
        fs::write(r.join(".gitignore"), "dist/\n").unwrap();
        write(&r.join("dist/keep.txt"), 10);
        run_git(&r, &["add", "-f", "dist/keep.txt"]);
        commit_all(&r);
        assert_eq!(tracks_anything(&r, "dist"), Ok(true));
    }

    #[test]
    fn tracked_check_ignores_case() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("repo");
        git_repo(&r);
        write(&r.join("dist/app.js"), 10);
        commit_all(&r);
        assert_eq!(tracks_anything(&r, "DIST"), Ok(true));
    }

    #[test]
    fn nested_repo_is_judged_by_the_inner_repo() {
        let t = tempfile::tempdir().unwrap();
        let outer = t.path().join("outer");
        git_repo(&outer);
        fs::write(outer.join(".gitignore"), "inner/\n").unwrap();
        commit_all(&outer);
        let inner = outer.join("inner");
        git_repo(&inner);
        write(&inner.join("dist/app.js"), 10);
        commit_all(&inner);
        assert_eq!(tracks_anything(&inner, "dist"), Ok(true));
        let top = toplevel(&inner).unwrap().unwrap();
        assert!(top.ends_with("inner"));
    }

    #[test]
    fn no_repo_is_none() {
        let t = tempfile::tempdir().unwrap();
        if has_git_marker(t.path()) {
            eprintln!("skipped: the temp folder is inside a git repo on this machine");
            return;
        }
        assert_eq!(toplevel(t.path()), Ok(None));
    }

    #[test]
    fn broken_git_marker_is_an_error() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join(".git"), "garbage").unwrap();
        assert!(toplevel(t.path()).is_err());
    }

    #[test]
    fn badge_and_last_commit() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("repo");
        git_repo(&r);
        write(&r.join("a.txt"), 1);
        commit_all(&r);
        let info = repo_info(&r);
        assert_eq!(info.badge, GitBadge::Clean);
        assert!(info.last_commit.unwrap() > 1_600_000_000);
        write(&r.join("new.txt"), 1);
        assert_eq!(repo_info(&r).badge, GitBadge::Dirty);
    }
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test git::`
Expected: compile errors.

- [ ] **Step 3: Implement (above the tests)**

```rust
//! Git questions about a candidate, answered conservatively: any doubt is an error.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::proc::{self, Output, ProcError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitBadge {
    Clean,
    Dirty,
    NoGit,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct RepoInfo {
    pub badge: GitBadge,
    pub last_commit: Option<i64>,
}

const TIMEOUT: Duration = Duration::from_secs(60);
const ENV: &[(&str, &str)] = &[("GIT_OPTIONAL_LOCKS", "0"), ("GIT_TERMINAL_PROMPT", "0")];
/// Inherited variables that would point git at a different repo than the
/// folder's own: always removed.
const REMOVE_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_COMMON_DIR",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
];

fn git(cwd: &Path, args: &[&str]) -> Result<Output, ProcError> {
    proc::run("git", args, Some(cwd), ENV, REMOVE_ENV, TIMEOUT)
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).trim().to_string()
}

/// Is there a `.git` (folder or file) at `dir` or above?
pub fn has_git_marker(dir: &Path) -> bool {
    dir.ancestors().any(|a| std::fs::symlink_metadata(a.join(".git")).is_ok())
}

/// The innermost repository containing `dir`. `Ok(None)` = not in a repo.
/// Any git failure where a `.git` exists is an `Err` (never "no repo").
pub fn toplevel(dir: &Path) -> Result<Option<PathBuf>, String> {
    match git(dir, &["rev-parse", "--show-toplevel"]) {
        Ok(o) if o.code == Some(0) => {
            Ok(Some(PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())))
        }
        Ok(o) if has_git_marker(dir) => Err(format!("git error: {}", stderr(&o))),
        Ok(_) => Ok(None),
        Err(ProcError::NotFound) if has_git_marker(dir) => Err("git is not installed".into()),
        Err(ProcError::NotFound) => Ok(None),
        Err(e) => Err(format!("git failed: {e}")),
    }
}

/// Does git track any file inside `parent/name`? Case-insensitive pathspec, so a
/// folder renamed only in case can't hide tracked files.
pub fn tracks_anything(parent: &Path, name: &str) -> Result<bool, String> {
    let spec = format!(":(icase){name}");
    match git(parent, &["ls-files", "-z", "--", &spec]) {
        Ok(o) if o.code == Some(0) => Ok(!o.stdout.is_empty()),
        Ok(o) => Err(format!("git ls-files failed: {}", stderr(&o))),
        Err(e) => Err(format!("git failed: {e}")),
    }
}

/// Badge (clean/dirty/unknown) and last commit time for a repo top-level.
pub fn repo_info(top: &Path) -> RepoInfo {
    let badge = match git(top, &["status", "--porcelain", "--untracked-files=normal"]) {
        Ok(o) if o.code == Some(0) => {
            if o.stdout.iter().all(u8::is_ascii_whitespace) {
                GitBadge::Clean
            } else {
                GitBadge::Dirty
            }
        }
        _ => GitBadge::Unknown,
    };
    let last_commit = git(top, &["log", "-1", "--format=%ct"])
        .ok()
        .filter(|o| o.code == Some(0))
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok());
    RepoInfo { badge, last_commit }
}

/// Per-scan cache of `repo_info` by repo top-level.
#[derive(Default)]
pub struct GitCache {
    repos: Mutex<HashMap<PathBuf, RepoInfo>>,
}

impl GitCache {
    pub fn repo_info(&self, top: &Path) -> RepoInfo {
        if let Some(r) = self.repos.lock().unwrap().get(top) {
            return r.clone();
        }
        let r = repo_info(top);
        self.repos.lock().unwrap().insert(top.to_path_buf(), r.clone());
        r
    }
}
```

- [ ] **Step 4: Run to verify pass**

Run: `cargo test git::`
Expected: 8 passed. (Requires `git` on PATH.)

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/git.rs src-tauri/src/lib.rs
git commit -m "feat: conservative git checks (innermost repo, tracked files, badge)"
```

---

### Task 6: Skip set and candidate walker

**Files:** Create `src-tauri/src/sources/mod.rs`, `src-tauri/src/sources/project.rs`; add `mod sources;` to `lib.rs`.

- [ ] **Step 1: Create `src-tauri/src/sources/mod.rs`**

```rust
//! Where candidates come from. Step 1 has one source: project folders.
pub mod project;
```

- [ ] **Step 2: Write the failing tests (new file `sources/project.rs`)**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{junction, tmp, write};
    use std::fs;
    use std::sync::Mutex;

    fn find(roots: &[PathBuf], skip: &SkipSet) -> Vec<PathBuf> {
        let out = Mutex::new(Vec::new());
        let stats = WalkStats::default();
        find_candidates(roots, skip, &AtomicBool::new(false), &stats, &|f: Found| {
            out.lock().unwrap().push(f.path)
        });
        let mut v = out.into_inner().unwrap();
        v.sort();
        v
    }

    fn none() -> SkipSet {
        SkipSet::new(Vec::<PathBuf>::new(), &[], None)
    }

    #[test]
    fn norm_strips_verbatim_prefix_and_keeps_missing_paths() {
        let (_t, root) = tmp();
        assert!(!root.to_string_lossy().starts_with(r"\\?\"));
        let missing = root.join("nope");
        assert_eq!(norm(&missing), missing);
    }

    #[test]
    fn finds_marked_folder_and_stops_there() {
        let (_t, root) = tmp();
        let p = root.join("proj");
        write(&p.join("package.json"), 2);
        write(&p.join("node_modules/pkg/package.json"), 2);
        write(&p.join("node_modules/pkg/node_modules/x/a.js"), 2);
        assert_eq!(find(&[root.clone()], &none()), vec![p.join("node_modules")]);
    }

    #[test]
    fn unmarked_rule_folder_is_walked_not_reported() {
        let (_t, root) = tmp();
        let b = root.join("build");
        write(&b.join("tool/Cargo.toml"), 2);
        write(&b.join("tool/target/x.o"), 2);
        assert_eq!(find(&[root.clone()], &none()), vec![b.join("tool").join("target")]);
    }

    #[test]
    fn never_enters_unmarked_node_modules() {
        let (_t, root) = tmp();
        let nm = root.join("node_modules");
        write(&nm.join("pkg/package.json"), 2);
        write(&nm.join("pkg/dist/index.js"), 2);
        assert!(find(&[root.clone()], &none()).is_empty());
    }

    #[test]
    fn skips_tool_areas_in_any_profile() {
        let (_t, root) = tmp();
        // root plays C:\Users; "alice" and "bob" are profiles.
        for p in ["alice/.vscode/extensions/x", "bob/AppData/Local/Programs/app", "bob/scoop/apps/y"] {
            write(&root.join(p).join("package.json"), 2);
            write(&root.join(p).join("node_modules/a.js"), 2);
        }
        write(&root.join("alice/work/package.json"), 2);
        write(&root.join("alice/work/node_modules/a.js"), 2);
        let skip = SkipSet::new(Vec::<PathBuf>::new(), &[], Some(root.clone()));
        assert_eq!(
            find(&[root.clone()], &skip),
            vec![root.join("alice").join("work").join("node_modules")]
        );
        // A root that is itself inside a tool area is not walked.
        assert!(find(&[root.join("alice/.vscode")], &skip).is_empty());
    }

    #[test]
    fn does_not_follow_junctions() {
        let (_t, base) = tmp();
        let outside = base.join("outside");
        write(&outside.join("package.json"), 2);
        write(&outside.join("node_modules/a.js"), 2);
        let root = base.join("root");
        fs::create_dir(&root).unwrap();
        junction(&root.join("link"), &outside);
        assert!(find(&[root], &none()).is_empty());
    }

    #[test]
    fn path_and_name_exclusions() {
        let (_t, root) = tmp();
        for p in ["a", "b"] {
            write(&root.join(p).join("Cargo.toml"), 2);
            write(&root.join(p).join("target/x"), 2);
        }
        let skip = SkipSet::new(vec![root.join("a")], &[], None);
        assert_eq!(find(&[root.clone()], &skip), vec![root.join("b").join("target")]);
        let skip = SkipSet::new(Vec::<PathBuf>::new(), &["TARGET".to_string()], None);
        assert!(find(&[root.clone()], &skip).is_empty());
    }

    #[test]
    fn exclusion_written_differently_still_matches() {
        let (_t, root) = tmp();
        write(&root.join("a/Cargo.toml"), 2);
        write(&root.join("a/target/x"), 2);
        let odd = PathBuf::from(root.join("A").to_string_lossy().replace('\\', "/").to_uppercase());
        let skip = SkipSet::new(vec![odd], &[], None);
        assert!(find(&[root.clone()], &skip).is_empty());
    }

    #[test]
    fn case_insensitive_and_python() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/Node_Modules/a"), 2);
        write(&root.join("py/app.py"), 2);
        write(&root.join("py/__pycache__/app.pyc"), 2);
        assert_eq!(
            find(&[root.clone()], &none()),
            vec![root.join("p").join("Node_Modules"), root.join("py").join("__pycache__")]
        );
    }
}
```

- [ ] **Step 3: Run to verify failure**

Run: `cargo test sources::`
Expected: compile errors.

- [ ] **Step 4: Implement (above the tests)**

```rust
//! Project-folder walker: finds rule folders with a marker beside them and
//! never descends into them, into links, or into protected/tool areas.

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use rayon::prelude::*;

use crate::exclude::Excluder;
use crate::platform::{self, ATTR_DIRECTORY, ATTR_REPARSE_POINT};
use crate::rules::{self, Rule};

/// Canonical long-name form without the `\\?\` prefix: resolves 8.3 short
/// names, `subst`/mapped drives, case and `/`. A path that can't be resolved
/// (e.g. doesn't exist) is returned unchanged.
pub fn norm(p: &Path) -> PathBuf {
    let Ok(c) = fs::canonicalize(p) else { return p.to_path_buf() };
    let s = c.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        c
    }
}

/// Lowercased, backslash-separated, trailing-backslash key for prefix tests.
/// Callers pass normalized paths (`norm`), or paths built from one by `join`.
fn key(p: &Path) -> String {
    let mut s = p.to_string_lossy().replace('/', "\\").to_lowercase();
    if !s.ends_with('\\') {
        s.push('\\');
    }
    s
}

/// Everything the walker and safety checks must stay out of.
pub struct SkipSet {
    prefixes: Vec<String>,
    names: Excluder,
    /// The folder holding user profiles (`C:\Users`). Inside every profile,
    /// dot-folders, `AppData` and `scoop` are tool areas.
    users_root: Option<String>,
}

impl SkipSet {
    /// Prefixes and `users_root` are normalized here, so they may be written
    /// in any form (short names, `/`, other case).
    pub fn new(
        path_prefixes: impl IntoIterator<Item = PathBuf>,
        name_patterns: &[String],
        users_root: Option<PathBuf>,
    ) -> Self {
        SkipSet {
            prefixes: path_prefixes.into_iter().map(|p| key(&norm(&p))).collect(),
            names: Excluder::new(name_patterns),
            users_root: users_root.map(|p| key(&norm(&p))),
        }
    }

    /// Protected roots and tool areas from the environment, plus the user's
    /// path and name exclusions.
    pub fn standard(path_exclusions: &[String], name_exclusions: &[String]) -> Self {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let mut prefixes: Vec<PathBuf> = [
            "WINDIR",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramW6432",
            "ProgramData",
            "APPDATA",
            "LOCALAPPDATA",
        ]
        .iter()
        .filter_map(|k| env(k))
        .collect();
        prefixes.extend(path_exclusions.iter().map(PathBuf::from));
        let users_root = env("USERPROFILE").and_then(|p| p.parent().map(Path::to_path_buf));
        SkipSet::new(prefixes, name_exclusions, users_root)
    }

    /// Is `p` (normalized) at or under a skipped prefix, or in a tool area?
    pub fn skips_path(&self, p: &Path) -> bool {
        let k = key(p);
        self.prefixes.iter().any(|pre| k.starts_with(pre)) || self.in_tool_area(&k)
    }

    pub fn skips_name(&self, name: &str) -> bool {
        self.names.matches(name)
    }

    /// `<users_root>\<profile>\<x>\…` where `x` is a dot-folder, `AppData` or `scoop`.
    fn in_tool_area(&self, k: &str) -> bool {
        let Some(users) = &self.users_root else { return false };
        let Some(rest) = k.strip_prefix(users.as_str()) else { return false };
        let mut parts = rest.split('\\');
        let (Some(_profile), Some(x)) = (parts.next(), parts.next()) else { return false };
        !x.is_empty() && (x.starts_with('.') || x == "appdata" || x == "scoop")
    }
}

pub struct Found {
    pub path: PathBuf,
    pub rule: &'static Rule,
}

#[derive(Default)]
pub struct WalkStats {
    pub skipped_unreadable: AtomicU64,
}

pub fn find_candidates(
    roots: &[PathBuf],
    skip: &SkipSet,
    cancel: &AtomicBool,
    stats: &WalkStats,
    on_found: &(dyn Fn(Found) + Sync),
) {
    roots.par_iter().for_each(|r| {
        let r = norm(r);
        let inside_never_descend = r
            .components()
            .any(|c| rules::never_descend(&c.as_os_str().to_string_lossy()));
        if skip.skips_path(&r) || inside_never_descend || platform::is_reparse(&r).unwrap_or(true) {
            return;
        }
        walk(&r, skip, cancel, stats, on_found);
    });
}

fn walk(
    dir: &Path,
    skip: &SkipSet,
    cancel: &AtomicBool,
    stats: &WalkStats,
    on_found: &(dyn Fn(Found) + Sync),
) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let entries: Vec<fs::DirEntry> = match fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(Result::ok).collect(),
        Err(_) => {
            stats.skipped_unreadable.fetch_add(1, Ordering::Relaxed);
            return;
        }
    };
    let names: Vec<String> = entries
        .iter()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let mut subdirs = Vec::new();
    for (e, name) in entries.iter().zip(&names) {
        // DirEntry::metadata does not follow links on Windows.
        let Ok(md) = e.metadata() else {
            stats.skipped_unreadable.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        let attrs = md.file_attributes();
        if attrs & ATTR_DIRECTORY == 0 || attrs & ATTR_REPARSE_POINT != 0 {
            continue;
        }
        let path = e.path();
        if skip.skips_name(name) || skip.skips_path(&path) {
            continue;
        }
        if let Some(rule) = rules::rule_for(name) {
            if rule.marker_present(names.iter().map(String::as_str)) {
                on_found(Found { path, rule });
                continue;
            }
        }
        if rules::never_descend(name) {
            continue;
        }
        subdirs.push(path);
    }
    subdirs
        .par_iter()
        .for_each(|d| walk(d, skip, cancel, stats, on_found));
}
```

- [ ] **Step 5: Run to verify pass**

Run: `cargo test sources::`
Expected: 9 passed.

- [ ] **Step 6: Commit**

```bash
git add src-tauri/src/sources src-tauri/src/lib.rs
git commit -m "feat: candidate walker that stops at junk and skips links and tool areas"
```

---

### Task 7: Safety assessment

**Files:** Create `src-tauri/src/safety.rs`; add `mod safety;` to `lib.rs`.

- [ ] **Step 1: Write the failing tests (new file)**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{commit_all, git_repo, junction, write};
    use std::fs;

    fn none() -> SkipSet {
        SkipSet::new(Vec::<PathBuf>::new(), &[], None)
    }

    #[test]
    fn no_git_node_modules_is_eligible() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("p/package.json"), 2);
        write(&t.path().join("p/node_modules/a.js"), 2);
        let a = assess(&t.path().join("p/node_modules"), &none(), &GitCache::default());
        assert_eq!(a.eligible, Ok(()));
        assert_eq!(a.badge, GitBadge::NoGit);
    }

    #[test]
    fn vanished_marker_is_not_eligible() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("p/node_modules/a.js"), 2);
        let a = assess(&t.path().join("p/node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.is_err());
    }

    #[test]
    fn under_a_junction_is_not_eligible() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("real");
        write(&real.join("package.json"), 2);
        write(&real.join("node_modules/a.js"), 2);
        let link = t.path().join("link");
        junction(&link, &real);
        let a = assess(&link.join("node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("link"));
    }

    #[test]
    fn tracked_folder_is_not_eligible() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("r");
        git_repo(&r);
        write(&r.join("package.json"), 2);
        write(&r.join("dist/app.js"), 2);
        commit_all(&r);
        let a = assess(&r.join("dist"), &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("tracks"));
        assert_eq!(a.badge, GitBadge::Clean);
    }

    #[test]
    fn ignored_folder_in_clean_repo_is_eligible() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("r");
        git_repo(&r);
        write(&r.join("package.json"), 2);
        fs::write(r.join(".gitignore"), "node_modules/\n").unwrap();
        commit_all(&r);
        write(&r.join("node_modules/a.js"), 2);
        let a = assess(&r.join("node_modules"), &none(), &GitCache::default());
        assert_eq!(a.eligible, Ok(()));
        assert_eq!(a.badge, GitBadge::Clean);
        assert!(a.last_commit.is_some());
    }

    #[test]
    fn git_error_is_not_eligible() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join(".git"), "garbage").unwrap();
        write(&t.path().join("package.json"), 2);
        write(&t.path().join("node_modules/a.js"), 2);
        let a = assess(&t.path().join("node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.is_err());
        assert_eq!(a.badge, GitBadge::Unknown);
    }

    #[test]
    fn excluded_path_is_not_eligible() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("p/package.json"), 2);
        write(&t.path().join("p/node_modules/a.js"), 2);
        let skip = SkipSet::new(vec![t.path().join("p")], &[], None);
        let a = assess(&t.path().join("p/node_modules"), &skip, &GitCache::default());
        assert!(a.eligible.is_err());
    }

    #[test]
    fn repo_inside_candidate_is_not_eligible() {
        // e.g. a gh-pages deploy clone in dist/ with unpushed commits.
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("r");
        git_repo(&r);
        write(&r.join("package.json"), 2);
        fs::write(r.join(".gitignore"), "dist/\n").unwrap();
        commit_all(&r);
        let d = r.join("dist");
        git_repo(&d);
        write(&d.join("index.html"), 2);
        commit_all(&d);
        let a = assess(&d, &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("git repository"));
    }

    #[test]
    fn untracked_unignored_folder_is_eligible() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("r");
        git_repo(&r);
        write(&r.join("Cargo.toml"), 2);
        commit_all(&r);
        write(&r.join("target/x.o"), 2);
        let a = assess(&r.join("target"), &none(), &GitCache::default());
        assert_eq!(a.eligible, Ok(()));
        assert_eq!(a.badge, GitBadge::Dirty, "untracked target shows as a change");
    }

    #[test]
    fn nested_repo_tracking_is_judged_by_inner_repo() {
        let t = tempfile::tempdir().unwrap();
        let outer = t.path().join("outer");
        git_repo(&outer);
        fs::write(outer.join(".gitignore"), "inner/\n").unwrap();
        commit_all(&outer);
        let inner = outer.join("inner");
        git_repo(&inner);
        write(&inner.join("package.json"), 2);
        write(&inner.join("dist/app.js"), 2);
        commit_all(&inner);
        let a = assess(&inner.join("dist"), &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("tracks"));
    }
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test safety::`
Expected: compile errors.

- [ ] **Step 3: Implement (above the tests)**

```rust
//! Every eligibility check for a project candidate. Called at scan time and
//! again immediately before deleting.

use std::fs;
use std::path::{Path, PathBuf};

use crate::git::{self, GitBadge, GitCache};
use crate::platform;
use crate::rules;
use crate::sources::project::{norm, SkipSet};

pub struct Assessment {
    /// `Err(reason)` when the candidate must not be deleted.
    pub eligible: Result<(), String>,
    pub badge: GitBadge,
    pub last_commit: Option<i64>,
}

pub fn assess(path: &Path, skip: &SkipSet, git_cache: &GitCache) -> Assessment {
    let no = |reason: &str, badge| Assessment {
        eligible: Err(reason.to_string()),
        badge,
        last_commit: None,
    };
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return no("Not a project folder", GitBadge::Unknown);
    };
    let name = name.to_string_lossy();

    // 1. Rule + marker beside it.
    let Some(rule) = rules::rule_for(&name) else {
        return no("No longer matches a rule", GitBadge::Unknown);
    };
    let siblings: Vec<String> = match fs::read_dir(parent) {
        Ok(rd) => rd
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => return no("Project folder can't be read", GitBadge::Unknown),
    };
    if !rule.marker_present(siblings.iter().map(String::as_str)) {
        return no("Project marker file is missing", GitBadge::Unknown);
    }

    // 2. No link anywhere on the path.
    for a in path.ancestors() {
        if a.parent().is_none() {
            break; // drive root
        }
        match platform::is_reparse(a) {
            Ok(false) => {}
            Ok(true) => return no("Inside a link or cloud folder", GitBadge::Unknown),
            Err(_) => return no("Path can't be read", GitBadge::Unknown),
        }
    }

    // 3. Exclusions, protected and tool areas (judged on the normalized path),
    //    and never inside a folder the walker would not enter.
    if skip.skips_path(&norm(path)) || skip.skips_name(&name) {
        return no("Excluded or protected location", GitBadge::Unknown);
    }
    let inside_never_descend = parent
        .components()
        .any(|c| rules::never_descend(&c.as_os_str().to_string_lossy()));
    if inside_never_descend {
        return no("Inside a dependency or tool folder", GitBadge::Unknown);
    }

    // 4a. A repository inside the candidate (worktree, nested clone) holds
    //     work git can't see from the parent: never eligible. `size.rs` also
    //     looks for `.git` at every depth.
    if fs::symlink_metadata(path.join(".git")).is_ok() {
        return no("Contains a git repository", GitBadge::Unknown);
    }

    // 4b. Git: nothing tracked inside, judged by the innermost repo.
    let top: Option<PathBuf> = match git::toplevel(parent) {
        Ok(t) => t,
        Err(e) => return no(&format!("Git check failed: {e}"), GitBadge::Unknown),
    };
    let Some(top) = top else {
        return Assessment { eligible: Ok(()), badge: GitBadge::NoGit, last_commit: None };
    };
    let info = git_cache.repo_info(&top);
    let eligible = match git::tracks_anything(parent, &name) {
        Ok(false) => Ok(()),
        Ok(true) => Err("Git tracks files in this folder".to_string()),
        Err(e) => Err(format!("Git check failed: {e}")),
    };
    Assessment { eligible, badge: info.badge, last_commit: info.last_commit }
}
```

- [ ] **Step 4: Run to verify pass**

Run: `cargo test safety::`
Expected: 10 passed.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/safety.rs src-tauri/src/lib.rs
git commit -m "feat: safety assessment for project candidates"
```

---

### Task 8: Sizing

**Files:** Create `src-tauri/src/size.rs`; add `mod size;` to `lib.rs`.

- [ ] **Step 1: Write the failing tests (new file)**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{junction, write};
    use std::fs;

    fn size(p: &Path) -> Measured {
        size_of(p, &Seen::default(), &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn git_repo_at_any_depth_is_flagged() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("a.js"), 10);
        assert!(!size(t.path()).has_git);
        fs::create_dir_all(t.path().join("deep/clone/.git")).unwrap();
        assert!(size(t.path()).has_git);
        let t2 = tempfile::tempdir().unwrap();
        write(&t2.path().join("wt/.git"), 10); // worktree-style .git file
        assert!(size(t2.path()).has_git);
    }

    #[test]
    fn sums_allocated_size_recursively() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("a.bin"), 100_000);
        write(&t.path().join("sub/b.bin"), 50_000);
        let s = size(t.path());
        assert!(s.bytes >= 150_000);
        assert_eq!(s.files, 2);
    }

    #[test]
    fn hard_links_count_once() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("a.bin"), 100_000);
        let before = size(t.path()).bytes;
        fs::hard_link(t.path().join("a.bin"), t.path().join("b.bin")).unwrap();
        assert_eq!(size(t.path()).bytes, before);
    }

    #[test]
    fn hard_links_count_once_across_candidates() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("x/a.bin"), 100_000);
        fs::create_dir(t.path().join("y")).unwrap();
        fs::hard_link(t.path().join("x/a.bin"), t.path().join("y/a.bin")).unwrap();
        let seen = Seen::default();
        let no = AtomicBool::new(false);
        let x = size_of(&t.path().join("x"), &seen, &no).unwrap().bytes;
        let y = size_of(&t.path().join("y"), &seen, &no).unwrap().bytes;
        assert!(x >= 100_000);
        assert_eq!(y, 0);
    }

    #[test]
    fn does_not_follow_junctions() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("outside/big.bin"), 500_000);
        let c = t.path().join("cand");
        fs::create_dir(&c).unwrap();
        junction(&c.join("link"), &t.path().join("outside"));
        assert_eq!(size(&c).bytes, 0);
    }

    #[test]
    fn pnpm_layout_is_flagged() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join(".pnpm")).unwrap();
        assert!(size(t.path()).pnpm);
    }

    #[test]
    fn missing_folder_is_an_error_and_cancel_is_an_error() {
        let t = tempfile::tempdir().unwrap();
        assert!(size_of(&t.path().join("nope"), &Seen::default(), &AtomicBool::new(false)).is_err());
        write(&t.path().join("a"), 10);
        assert!(size_of(t.path(), &Seen::default(), &AtomicBool::new(true)).is_err());
    }
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test size::`
Expected: compile errors.

- [ ] **Step 3: Implement (above the tests)**

```rust
//! What deleting a folder would free: allocated bytes, hard-linked files counted
//! once per scan, links and cloud placeholders skipped.

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::platform::{self, ATTR_DIRECTORY, ATTR_NOT_LOCAL, ATTR_REPARSE_POINT};

/// (volume serial, file id) pairs already counted in this scan.
#[derive(Default)]
pub struct Seen {
    ids: Mutex<HashSet<(u32, i64)>>,
}

pub struct Measured {
    pub bytes: u64,
    pub files: u64,
    /// Folder has a `.pnpm` child: files are hard links into the pnpm store.
    pub pnpm: bool,
    /// A `.git` folder or file exists somewhere inside: a repository whose
    /// work the parent repo can't see. Such a folder is never deleted.
    pub has_git: bool,
}

pub fn size_of(dir: &Path, seen: &Seen, cancel: &AtomicBool) -> io::Result<Measured> {
    let pnpm = dir.join(".pnpm").is_dir();
    let mut has_git = false;
    let (mut bytes, mut files) = (0u64, 0u64);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let (vol, entries) = match platform::list_dir(&d) {
            Ok(x) => x,
            Err(e) if d == dir => return Err(e),
            Err(_) => continue, // unreadable subfolder: not counted
        };
        let mut fresh: Vec<(i64, u64)> = Vec::new();
        for e in entries {
            if e.name.eq_ignore_ascii_case(".git") {
                has_git = true;
            }
            if e.attributes & ATTR_REPARSE_POINT != 0 {
                continue;
            }
            if e.attributes & ATTR_DIRECTORY != 0 {
                stack.push(d.join(&e.name));
                continue;
            }
            if e.attributes & ATTR_NOT_LOCAL != 0 {
                continue;
            }
            fresh.push((e.file_id, e.allocation_size));
        }
        let mut ids = seen.ids.lock().unwrap();
        for (id, sz) in fresh {
            // id 0 = filesystem without ids (FAT): count every file.
            if id == 0 || ids.insert((vol, id)) {
                bytes += sz;
                files += 1;
            }
        }
    }
    Ok(Measured { bytes, files, pnpm, has_git })
}
```

- [ ] **Step 4: Run to verify pass**

Run: `cargo test size::`
Expected: 7 passed.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/size.rs src-tauri/src/lib.rs
git commit -m "feat: allocated-size measurement with hard links counted once"
```

---

### Task 9: Delete

**Files:** Create `src-tauri/src/delete.rs`; add `mod delete;` to `lib.rs`.

- [ ] **Step 1: Write the failing tests (new file)**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{junction, write};

    #[test]
    fn deletes_tree() {
        let t = tempfile::tempdir().unwrap();
        let c = t.path().join("node_modules");
        write(&c.join("a/b/c.js"), 100);
        delete_tree(&c).unwrap();
        assert!(!c.exists());
    }

    #[test]
    fn junction_inside_is_removed_but_target_survives() {
        let t = tempfile::tempdir().unwrap();
        let keep = t.path().join("source/precious.txt");
        write(&keep, 100);
        let c = t.path().join("node_modules");
        write(&c.join("a.js"), 10);
        junction(&c.join("linked-pkg"), &t.path().join("source"));
        delete_tree(&c).unwrap();
        assert!(!c.exists());
        assert!(keep.exists(), "junction target must not be touched");
    }

    #[test]
    fn read_only_files_are_deleted() {
        let t = tempfile::tempdir().unwrap();
        let c = t.path().join("target");
        let f = c.join("ro.bin");
        write(&f, 10);
        let mut p = fs::metadata(&f).unwrap().permissions();
        p.set_readonly(true);
        fs::set_permissions(&f, p).unwrap();
        delete_tree(&c).unwrap();
        assert!(!c.exists());
    }

    #[test]
    fn missing_folder_is_fine() {
        let t = tempfile::tempdir().unwrap();
        delete_tree(&t.path().join("gone")).unwrap();
    }
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test delete::`
Expected: compile errors.

- [ ] **Step 3: Implement (above the tests)**

```rust
//! Permanent folder delete. `std::fs::remove_dir_all` on Windows removes links
//! as links (never follows a junction or symlink) and resists path swaps.

use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use crate::platform::{ATTR_READONLY, ATTR_REPARSE_POINT};

pub fn delete_tree(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(first) => {
            clear_readonly(path);
            match fs::remove_dir_all(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(_) => Err(first),
            }
        }
    }
}

/// Clear read-only on everything under `dir`, never crossing a link.
#[allow(clippy::permissions_set_readonly_false)]
fn clear_readonly(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.filter_map(Result::ok) {
        let p = e.path();
        let Ok(md) = fs::symlink_metadata(&p) else { continue };
        let attrs = md.file_attributes();
        if attrs & ATTR_REPARSE_POINT != 0 {
            continue;
        }
        if attrs & ATTR_READONLY != 0 {
            let mut perm = md.permissions();
            perm.set_readonly(false);
            let _ = fs::set_permissions(&p, perm);
        }
        if md.is_dir() {
            clear_readonly(&p);
        }
    }
}
```

- [ ] **Step 4: Run to verify pass**

Run: `cargo test delete::`
Expected: 4 passed. If `junction_inside_is_removed_but_target_survives` fails, **stop**: the toolchain's `remove_dir_all` is not link-safe and the spec's delete invariant needs a hand-written walker. Report it before continuing.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/delete.rs src-tauri/src/lib.rs
git commit -m "feat: link-safe permanent folder delete"
```

---

### Task 10: Model types and default ticks

**Files:** Modify `src-tauri/src/model.rs`; create `src-tauri/src/defaults.rs`; add `mod defaults;` to `lib.rs`.

- [ ] **Step 1: Append to `src-tauri/src/model.rs`**

Change the first line to `use serde::{Deserialize, Serialize};` and append:

```rust
use crate::git::GitBadge;

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CandidateKind {
    ProjectFolder,
}

/// One thing Sweep could delete. `id` is the path.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub id: String,
    pub kind: CandidateKind,
    pub path: String,
    /// Folder name, e.g. `node_modules`.
    pub folder: String,
    /// The project folder containing it.
    pub project: String,
    pub size: Option<u64>,
    pub badge: GitBadge,
    pub last_touched: Option<i64>,
    pub eligible: bool,
    /// Why it isn't eligible.
    pub reason: Option<String>,
    /// Extra information (e.g. pnpm sharing).
    pub note: Option<String>,
    pub pre_ticked: bool,
    /// Why an eligible item was not pre-ticked (shown on the row).
    pub tick_reason: Option<String>,
    /// Canonical path at scan time; a mismatch at delete time skips the item.
    pub canonical: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub scan_id: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub candidates: Vec<Candidate>,
    pub skipped_dirs: u64,
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum CleanOutcome {
    Freed { bytes: u64 },
    Partial { freed: u64, reason: String },
    Failed { reason: String },
    Skipped { reason: String },
    DryRun { bytes: u64 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanItemResult {
    pub id: String,
    pub outcome: CleanOutcome,
}
```

- [ ] **Step 2: Write the failing tests (new file `src-tauri/src/defaults.rs`)**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CandidateKind;

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_800_000_000;

    fn cand(folder: &str, badge: GitBadge, age_days: i64, eligible: bool) -> Candidate {
        Candidate {
            id: folder.into(),
            kind: CandidateKind::ProjectFolder,
            path: folder.into(),
            folder: folder.into(),
            project: "p".into(),
            size: Some(1),
            badge,
            last_touched: Some(NOW - age_days * DAY),
            eligible,
            reason: None,
            note: None,
            pre_ticked: false,
            tick_reason: None,
            canonical: folder.into(),
        }
    }

    #[test]
    fn reasons_explain_why_not_ticked() {
        let r = |c: &Candidate| tick_decision(c, NOW, 30).unwrap_err();
        assert_eq!(r(&cand("dist", GitBadge::Dirty, 90, true)), "Project has uncommitted changes");
        assert_eq!(r(&cand("dist", GitBadge::Clean, 3, true)), "Project touched in the last 30 days");
        assert_eq!(r(&cand("dist", GitBadge::NoGit, 90, true)), "Not a git project; check before deleting");
        assert_eq!(r(&cand(".venv", GitBadge::Clean, 90, true)), "Virtual environments may not rebuild exactly");
    }

    #[test]
    fn clean_repo_older_than_threshold_is_ticked() {
        assert!(pre_ticked(&cand("dist", GitBadge::Clean, 31, true), NOW, 30));
        assert!(!pre_ticked(&cand("dist", GitBadge::Clean, 29, true), NOW, 30));
    }

    #[test]
    fn dirty_unknown_and_ineligible_never_ticked() {
        assert!(!pre_ticked(&cand("node_modules", GitBadge::Dirty, 90, true), NOW, 30));
        assert!(!pre_ticked(&cand("node_modules", GitBadge::Unknown, 90, true), NOW, 30));
        assert!(!pre_ticked(&cand("node_modules", GitBadge::Clean, 90, false), NOW, 30));
    }

    #[test]
    fn no_git_only_safe_folders() {
        assert!(pre_ticked(&cand("node_modules", GitBadge::NoGit, 90, true), NOW, 30));
        assert!(pre_ticked(&cand("target", GitBadge::NoGit, 90, true), NOW, 30));
        assert!(!pre_ticked(&cand("dist", GitBadge::NoGit, 90, true), NOW, 30));
        assert!(!pre_ticked(&cand("build", GitBadge::NoGit, 90, true), NOW, 30));
    }

    #[test]
    fn venvs_never_ticked() {
        assert!(!pre_ticked(&cand(".venv", GitBadge::Clean, 90, true), NOW, 30));
        assert!(!pre_ticked(&cand("venv", GitBadge::NoGit, 90, true), NOW, 30));
    }

    #[test]
    fn unknown_last_touched_not_ticked() {
        let mut c = cand("target", GitBadge::Clean, 90, true);
        c.last_touched = None;
        assert!(!pre_ticked(&c, NOW, 30));
    }

    #[test]
    fn last_touched_takes_newest_of_commit_and_files() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("a.txt"), "x").unwrap();
        let files = last_touched(t.path(), None).unwrap();
        assert!(files > 1_700_000_000);
        assert_eq!(last_touched(t.path(), Some(files + 100)), Some(files + 100));
        assert_eq!(last_touched(t.path(), Some(1)), Some(files));
    }
}
```

Add `mod defaults;` to `lib.rs`.

- [ ] **Step 3: Run to verify failure**

Run: `cargo test defaults::`
Expected: compile errors.

- [ ] **Step 4: Implement (above the tests)**

```rust
//! Which candidates start ticked, and how "last touched" is measured.

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::git::GitBadge;
use crate::model::Candidate;

const DAY: i64 = 86_400;
/// Without git we only pre-tick folders that are always regenerated.
const NO_GIT_PRETICK: &[&str] = &["node_modules", "target", ".next", "__pycache__", ".gradle"];

/// Later of the last commit and the newest file directly in `project`.
pub fn last_touched(project: &Path, last_commit: Option<i64>) -> Option<i64> {
    let newest_file = fs::read_dir(project).ok().and_then(|rd| {
        rd.filter_map(Result::ok)
            .filter_map(|e| e.metadata().ok())
            .filter(|m| m.is_file())
            .filter_map(|m| m.modified().ok())
            .filter_map(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .max()
    });
    match (newest_file, last_commit) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// `Ok(())` = start ticked; `Err(reason)` = why not (for eligible items).
pub fn tick_decision(c: &Candidate, now: i64, age_days: u32) -> Result<(), String> {
    if !c.eligible {
        return Err(c.reason.clone().unwrap_or_else(|| "Not eligible".into()));
    }
    let f = c.folder.to_ascii_lowercase();
    if f == ".venv" || f == "venv" {
        return Err("Virtual environments may not rebuild exactly".into());
    }
    match c.badge {
        GitBadge::Dirty => return Err("Project has uncommitted changes".into()),
        GitBadge::Unknown => return Err("Git state unknown".into()),
        GitBadge::NoGit if !NO_GIT_PRETICK.iter().any(|n| n.eq_ignore_ascii_case(&f)) => {
            return Err("Not a git project; check before deleting".into())
        }
        _ => {}
    }
    match c.last_touched {
        None => Err("Last change date unknown".into()),
        Some(t) if now - t < age_days as i64 * DAY => {
            Err(format!("Project touched in the last {age_days} days"))
        }
        Some(_) => Ok(()),
    }
}

pub fn pre_ticked(c: &Candidate, now: i64, age_days: u32) -> bool {
    tick_decision(c, now, age_days).is_ok()
}
```

- [ ] **Step 5: Run to verify pass**

Run: `cargo test defaults::`
Expected: 7 passed.

- [ ] **Step 6: Commit**

```bash
git add src-tauri/src/model.rs src-tauri/src/defaults.rs src-tauri/src/lib.rs
git commit -m "feat: candidate model and pre-tick rules"
```

---

### Task 11: Store

**Files:** Create `src-tauri/src/store.rs`; add `mod store;` to `lib.rs`.

- [ ] **Step 1: Write the failing tests (new file)**

```rust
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
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test store::`
Expected: compile errors.

- [ ] **Step 3: Implement (above the tests)**

```rust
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

/// Missing file → None. Unparseable file → renamed to `.bak`, None.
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
```

- [ ] **Step 4: Run to verify pass**

Run: `cargo test store::`
Expected: 5 passed.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/store.rs src-tauri/src/lib.rs
git commit -m "feat: settings, last-scan and history store"
```

---

### Task 12: Scan and clean pipelines

**Files:** Create `src-tauri/src/sweep.rs`, `src-tauri/src/clean.rs`; add `mod sweep;` and `mod clean;` to `lib.rs`.

- [ ] **Step 1: Write the failing tests — new file `src-tauri/src/sweep.rs`**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::write;

    #[derive(Default)]
    struct VecSink {
        found: Mutex<Vec<String>>,
        sized: Mutex<Vec<(String, u64)>>,
    }
    impl ScanSink for VecSink {
        fn found(&self, c: &Candidate) {
            self.found.lock().unwrap().push(c.id.clone());
        }
        fn sized(&self, id: &str, size: u64, _note: Option<&str>) {
            self.sized.lock().unwrap().push((id.to_string(), size));
        }
    }

    pub fn input(root: &Path) -> ScanInput {
        ScanInput {
            scan_id: "s1".into(),
            roots: vec![root.to_path_buf()],
            skip: SkipSet::new(Vec::<PathBuf>::new(), &[], None),
            age_days: 30,
            now: now_secs(),
        }
    }

    #[test]
    fn finds_assesses_and_sizes() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("p/package.json"), 2);
        write(&t.path().join("p/node_modules/a.bin"), 100_000);
        let sink = VecSink::default();
        let r = run_scan(&input(t.path()), &AtomicBool::new(false), &sink);
        assert_eq!(r.candidates.len(), 1);
        let c = &r.candidates[0];
        assert!(c.eligible);
        assert_eq!(c.badge, GitBadge::NoGit);
        assert!(c.size.unwrap() >= 100_000);
        assert!(!c.pre_ticked, "touched just now");
        assert_eq!(c.tick_reason.as_deref(), Some("Project touched in the last 30 days"));
        assert_eq!(sink.found.lock().unwrap().len(), 1);
        assert_eq!(sink.sized.lock().unwrap().len(), 1);
        assert!(!r.cancelled);
    }

    #[test]
    fn deep_repo_makes_candidate_ineligible() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("p/Cargo.toml"), 2);
        write(&t.path().join("p/target/deploy/.git/HEAD"), 2);
        let r = run_scan(&input(t.path()), &AtomicBool::new(false), &VecSink::default());
        let c = &r.candidates[0];
        assert!(!c.eligible);
        assert!(!c.pre_ticked);
        assert_eq!(c.reason.as_deref(), Some("Contains a git repository"));
    }

    #[test]
    fn cancelled_scan_is_marked() {
        let t = tempfile::tempdir().unwrap();
        let r = run_scan(&input(t.path()), &AtomicBool::new(true), &VecSink::default());
        assert!(r.cancelled);
    }
}
```

- [ ] **Step 2: Write the failing tests — new file `src-tauri/src/clean.rs`**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::now_secs;
    use crate::sweep::{run_scan, ScanInput, ScanSink};
    use crate::testutil::{junction, write};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    struct Quiet;
    impl ScanSink for Quiet {
        fn found(&self, _: &Candidate) {}
        fn sized(&self, _: &str, _: u64, _: Option<&str>) {}
    }

    fn none() -> SkipSet {
        SkipSet::new(Vec::<PathBuf>::new(), &[], None)
    }

    fn scan(root: &Path) -> Vec<Candidate> {
        let input = ScanInput {
            scan_id: "s".into(),
            roots: vec![root.to_path_buf()],
            skip: none(),
            age_days: 30,
            now: now_secs(),
        };
        run_scan(&input, &AtomicBool::new(false), &Quiet).candidates
    }

    fn project(root: &Path) -> PathBuf {
        let p = root.join("p");
        write(&p.join("package.json"), 2);
        write(&p.join("node_modules/a.bin"), 50_000);
        p
    }

    #[test]
    fn deletes_and_reports_freed() {
        let t = tempfile::tempdir().unwrap();
        let p = project(t.path());
        let c = scan(t.path());
        let r = run_clean(&c, &none(), false, &|_| {});
        assert!(matches!(r[0].outcome, CleanOutcome::Freed { bytes } if bytes >= 50_000));
        assert!(!p.join("node_modules").exists());
    }

    #[test]
    fn dry_run_deletes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let p = project(t.path());
        let c = scan(t.path());
        let r = run_clean(&c, &none(), true, &|_| {});
        assert!(matches!(r[0].outcome, CleanOutcome::DryRun { .. }));
        assert!(p.join("node_modules/a.bin").exists());
    }

    #[test]
    fn marker_removed_since_scan_is_skipped() {
        let t = tempfile::tempdir().unwrap();
        let p = project(t.path());
        let c = scan(t.path());
        fs::remove_file(p.join("package.json")).unwrap();
        let r = run_clean(&c, &none(), false, &|_| {});
        assert!(matches!(r[0].outcome, CleanOutcome::Skipped { .. }));
        assert!(p.join("node_modules").exists());
    }

    #[test]
    fn folder_swapped_for_junction_is_skipped() {
        let t = tempfile::tempdir().unwrap();
        let p = project(t.path());
        let c = scan(t.path());
        let precious = t.path().join("precious");
        write(&precious.join("keep.txt"), 10);
        fs::remove_dir_all(p.join("node_modules")).unwrap();
        junction(&p.join("node_modules"), &precious);
        let r = run_clean(&c, &none(), false, &|_| {});
        assert!(matches!(r[0].outcome, CleanOutcome::Skipped { .. }));
        assert!(precious.join("keep.txt").exists());
    }

    #[test]
    fn repo_created_inside_since_scan_is_skipped() {
        let t = tempfile::tempdir().unwrap();
        let p = project(t.path());
        let c = scan(t.path());
        write(&p.join("node_modules/sub/.git/HEAD"), 2);
        let r = run_clean(&c, &none(), false, &|_| {});
        assert!(matches!(&r[0].outcome, CleanOutcome::Skipped { reason } if reason.contains("git")));
        assert!(p.join("node_modules/a.bin").exists());
    }

    #[test]
    fn progress_callback_fires_per_item() {
        let t = tempfile::tempdir().unwrap();
        project(t.path());
        let c = scan(t.path());
        let n = std::sync::atomic::AtomicUsize::new(0);
        run_clean(&c, &none(), true, &|_| {
            n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        assert_eq!(n.into_inner(), 1);
    }
}
```

Add `mod sweep;` and `mod clean;` to `lib.rs`.

- [ ] **Step 3: Run to verify failure**

Run: `cargo test sweep:: clean::` (run each: `cargo test sweep::` then `cargo test clean::`)
Expected: compile errors.

- [ ] **Step 4: Implement `sweep.rs` (above its tests)**

```rust
//! Scan pipeline: walk → assess each candidate → size them all. Reports through
//! a `ScanSink` so the Tauri layer can stream events and tests can collect.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use rayon::prelude::*;

use crate::defaults;
use crate::git::GitCache;
use crate::model::{now_secs, Candidate, CandidateKind, ScanResult};
use crate::safety;
use crate::size::{self, Seen};
use crate::sources::project::{find_candidates, Found, SkipSet, WalkStats};

pub const PNPM_NOTE: &str =
    "Shared with the pnpm store: deleting it may free little while the store remains";

pub trait ScanSink: Sync {
    fn found(&self, c: &Candidate);
    fn sized(&self, id: &str, size: u64, note: Option<&str>);
}

pub struct ScanInput {
    pub scan_id: String,
    pub roots: Vec<PathBuf>,
    pub skip: SkipSet,
    pub age_days: u32,
    pub now: i64,
}

pub fn build_candidate(path: &Path, skip: &SkipSet, git: &GitCache, now: i64, age_days: u32) -> Candidate {
    let a = safety::assess(path, skip, git);
    let project = path.parent().unwrap_or(path);
    let id = path.to_string_lossy().into_owned();
    let mut c = Candidate {
        id: id.clone(),
        kind: CandidateKind::ProjectFolder,
        path: id,
        folder: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        project: project.to_string_lossy().into_owned(),
        size: None,
        badge: a.badge,
        last_touched: defaults::last_touched(project, a.last_commit),
        eligible: a.eligible.is_ok(),
        reason: a.eligible.err(),
        note: None,
        pre_ticked: false,
        tick_reason: None,
        canonical: fs::canonicalize(path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    set_tick(&mut c, now, age_days);
    c
}

fn set_tick(c: &mut Candidate, now: i64, age_days: u32) {
    let d = defaults::tick_decision(c, now, age_days);
    c.pre_ticked = d.is_ok();
    c.tick_reason = if c.eligible { d.err() } else { None };
}

pub fn run_scan(input: &ScanInput, cancel: &AtomicBool, sink: &dyn ScanSink) -> ScanResult {
    let git = GitCache::default();
    let stats = WalkStats::default();
    let found = Mutex::new(Vec::new());
    find_candidates(&input.roots, &input.skip, cancel, &stats, &|f: Found| {
        let c = build_candidate(&f.path, &input.skip, &git, input.now, input.age_days);
        sink.found(&c);
        found.lock().unwrap().push(c);
    });
    let mut cands = found.into_inner().unwrap();

    let seen = Seen::default();
    cands.par_iter_mut().for_each(|c| {
        match size::size_of(Path::new(&c.path), &seen, cancel) {
            Ok(s) => {
                c.size = Some(s.bytes);
                if s.pnpm {
                    c.note = Some(PNPM_NOTE.to_string());
                }
                if s.has_git {
                    // A repository somewhere inside: never deleted. The UI picks
                    // this up from the final results (`scan-done` → reload).
                    c.eligible = false;
                    c.reason = Some("Contains a git repository".to_string());
                    set_tick(c, input.now, input.age_days);
                }
                sink.sized(&c.id, s.bytes, c.note.as_deref());
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => c.note = Some(format!("Could not measure: {e}")),
        }
    });
    cands.sort_by(|a, b| b.size.cmp(&a.size));

    ScanResult {
        scan_id: input.scan_id.clone(),
        started_at: input.now,
        finished_at: Some(now_secs()),
        candidates: cands,
        skipped_dirs: stats.skipped_unreadable.load(Ordering::Relaxed),
        cancelled: cancel.load(Ordering::Relaxed),
    }
}
```

The test module in `sweep.rs` also needs `use crate::git::GitBadge;` (add it under `use super::*;`).

- [ ] **Step 5: Implement `clean.rs` (above its tests)**

```rust
//! Clean pipeline: re-check every item, then delete up to 4 at once.

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use rayon::prelude::*;

use crate::delete;
use crate::git::GitCache;
use crate::model::{Candidate, CleanItemResult, CleanOutcome};
use crate::safety;
use crate::size::{self, Measured, Seen};
use crate::sources::project::SkipSet;

pub fn run_clean(
    cands: &[Candidate],
    skip: &SkipSet,
    dry_run: bool,
    on_item: &(dyn Fn(&CleanItemResult) + Sync),
) -> Vec<CleanItemResult> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .expect("clean thread pool");
    let git = GitCache::default();
    pool.install(|| {
        cands
            .par_iter()
            .map(|c| {
                let r = CleanItemResult { id: c.id.clone(), outcome: clean_one(c, skip, &git, dry_run) };
                on_item(&r);
                r
            })
            .collect()
    })
}

fn measure(path: &Path) -> Option<Measured> {
    size::size_of(path, &Seen::default(), &AtomicBool::new(false)).ok()
}

fn clean_one(c: &Candidate, skip: &SkipSet, git: &GitCache, dry_run: bool) -> CleanOutcome {
    let path = Path::new(&c.path);
    let skipped = |r: &str| CleanOutcome::Skipped { reason: r.to_string() };
    if fs::symlink_metadata(path).is_err() {
        return skipped("No longer exists");
    }
    let canon = fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    if canon.is_empty() || canon != c.canonical {
        return skipped("Moved or replaced since the scan");
    }
    if let Err(reason) = safety::assess(path, skip, git).eligible {
        return CleanOutcome::Skipped { reason };
    }
    // Fresh measurement; it also re-checks for a repository at any depth.
    let Some(m) = measure(path) else {
        return skipped("Can't be read right now");
    };
    if m.has_git {
        return skipped("Contains a git repository");
    }
    let before = m.bytes;
    if dry_run {
        return CleanOutcome::DryRun { bytes: before };
    }
    match delete::delete_tree(path) {
        Ok(()) => CleanOutcome::Freed { bytes: before },
        Err(e) => {
            let remaining = if path.exists() { measure(path).map_or(before, |m| m.bytes) } else { 0 };
            if remaining < before {
                CleanOutcome::Partial { freed: before - remaining, reason: e.to_string() }
            } else {
                CleanOutcome::Failed { reason: e.to_string() }
            }
        }
    }
}
```

- [ ] **Step 6: Run to verify pass**

Run: `cargo test sweep::` then `cargo test clean::`
Expected: 3 passed, then 6 passed.

- [ ] **Step 7: Run all Rust tests**

Run: `cargo test`
Expected: all pass (existing Explore tests included).

- [ ] **Step 8: Commit**

```bash
git add src-tauri/src/sweep.rs src-tauri/src/clean.rs src-tauri/src/lib.rs
git commit -m "feat: scan and clean pipelines with re-check before delete"
```

---

### Task 13: Tauri commands

**Files:** Create `src-tauri/src/clean_cmds.rs`; modify `src-tauri/src/lib.rs`.

- [ ] **Step 1: Create `src-tauri/src/clean_cmds.rs`**

```rust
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
use crate::sources::project::SkipSet;
use crate::store::{HistoryEntry, Settings, Store};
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
        *self.0.busy.lock().unwrap() = Busy::Idle;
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

#[tauri::command]
pub fn get_settings(state: State<'_, Arc<AppState>>) -> Settings {
    state.store.load_settings()
}

#[tauri::command]
pub fn set_settings(state: State<'_, Arc<AppState>>, settings: Settings) -> Result<(), String> {
    state.store.save_settings(&settings).map_err(|e| e.to_string())
}

/// Latest results, with the current exclusions applied (so "Never sweep this"
/// sticks across reloads and restarts).
#[tauri::command]
pub fn get_results(state: State<'_, Arc<AppState>>) -> Option<ScanResult> {
    let mut last = state.last.lock().unwrap();
    if last.is_none() {
        *last = state.store.load_last_scan();
    }
    let mut r = last.clone()?;
    let settings = state.store.load_settings();
    let skip = SkipSet::new(
        settings.path_exclusions.iter().map(PathBuf::from),
        &settings.name_exclusions,
        None,
    );
    for c in r.candidates.iter_mut() {
        if c.eligible && (skip.skips_path(&PathBuf::from(&c.path)) || skip.skips_name(&c.folder)) {
            c.eligible = false;
            c.pre_ticked = false;
            c.tick_reason = None;
            c.reason = Some("Excluded by you".into());
        }
    }
    Some(r)
}

/// Start a scan with a caller-chosen id (so the UI can match events that
/// arrive before this call returns).
#[tauri::command]
pub fn scan_start(app: AppHandle, state: State<'_, Arc<AppState>>, scan_id: String) -> Result<(), String> {
    state.claim(Busy::Scanning)?;
    let st: Arc<AppState> = state.inner().clone();
    let cancel = Arc::new(AtomicBool::new(false));
    *st.cancel.lock().unwrap() = cancel.clone();
    let settings = st.store.load_settings();
    std::thread::spawn(move || {
        let _idle = IdleOnDrop(st.clone());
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
        drop(_idle);
        let _ = app.emit("scan-done", done);
    });
    Ok(())
}

#[tauri::command]
pub fn scan_cancel(state: State<'_, Arc<AppState>>) {
    state.cancel.lock().unwrap().store(true, Ordering::Relaxed);
}

#[tauri::command]
pub async fn clean(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    scan_id: String,
    ids: Vec<String>,
    dry_run: bool,
) -> Result<Vec<CleanItemResult>, String> {
    let st: Arc<AppState> = state.inner().clone();
    let wanted: HashSet<String> = ids.into_iter().collect();
    let cands: Vec<Candidate> = {
        let last = st.last.lock().unwrap();
        let r = last.as_ref().ok_or("No scan yet")?;
        if r.scan_id != scan_id {
            return Err("These results are out of date. Rescan first.".into());
        }
        r.candidates.iter().filter(|c| wanted.contains(&c.id)).cloned().collect()
    };
    if cands.len() != wanted.len() {
        return Err("Some items are not in the current scan. Rescan first.".into());
    }
    st.claim(Busy::Cleaning)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _idle = IdleOnDrop(st.clone());
        let settings = st.store.load_settings();
        // The mode the user confirmed, or dry run if settings say so: a
        // mismatch can only make the clean safer.
        let dry = dry_run || settings.dry_run;
        let skip = SkipSet::standard(&settings.path_exclusions, &settings.name_exclusions);
        let results = clean::run_clean(&cands, &skip, dry, &|r| {
            let _ = app.emit("clean-progress", r);
        });
        let at = now_secs();
        let history: Vec<HistoryEntry> = results
            .iter()
            .map(|r| HistoryEntry {
                at,
                path: r.id.clone(),
                outcome: r.outcome.clone(),
                dry_run: dry,
            })
            .collect();
        let _ = st.store.append_history(&history);

        // Drop freed items from the stored results; shrink partial ones.
        let mut last = st.last.lock().unwrap();
        if let Some(scan) = last.as_mut() {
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
            let _ = st.store.save_last_scan(scan);
        }
        results
    })
    .await
    .map_err(|e| format!("clean task failed: {e}"))
}
```

- [ ] **Step 2: Wire into `src-tauri/src/lib.rs`**

Replace the whole file with:

```rust
mod categories;
mod clean;
mod clean_cmds;
mod commands;
mod defaults;
mod delete;
mod drives;
mod exclude;
mod git;
mod model;
mod platform;
mod proc;
mod queries;
mod rules;
mod safety;
mod scan;
mod size;
mod sources;
mod store;
mod sweep;
#[cfg(test)]
mod testutil;

use std::sync::Arc;

use clean_cmds::AppState;
use commands::SharedScan;
use store::Store;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(SharedScan::default())
        .manage(Arc::new(AppState::new(Store::new(Store::default_dir()))))
        .invoke_handler(tauri::generate_handler![
            // Explore (UI hidden until build step 7)
            commands::scan,
            commands::get_children,
            commands::get_treemap,
            commands::get_largest_files,
            commands::get_type_breakdown,
            commands::list_drives,
            commands::open_in_explorer,
            // Clean
            clean_cmds::get_settings,
            clean_cmds::set_settings,
            clean_cmds::get_results,
            clean_cmds::scan_start,
            clean_cmds::scan_cancel,
            clean_cmds::clean,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
```

- [ ] **Step 3: Build and test**

Run: `cargo build` then `cargo test`
Expected: builds with no errors; all tests pass. Fix any `dead_code` warnings by removing unused items, not by `allow`.

- [ ] **Step 4: Commit**

```bash
git add src-tauri/src/clean_cmds.rs src-tauri/src/lib.rs
git commit -m "feat: Tauri commands for scanning and cleaning"
```

---

### Task 14: React setup

**Files:** Modify `package.json`, `vite.config.ts`, `tsconfig.json`, `index.html`; create `src/main.tsx`, `src/App.tsx`, `src/test/setup.ts`, `src/components/Titlebar.tsx`, `src/app.css`; delete `src/main.ts`, `src/state.ts`, `src/styles.css`, `src/views/`, `src/assets/`.

- [ ] **Step 1: Install dependencies**

```bash
npm install react@^19.3.1 react-dom@^19.3.1 @tanstack/react-virtual@latest @tauri-apps/api@^2.12.5 @tauri-apps/plugin-dialog@^2.8.4 @tauri-apps/plugin-opener@^2.7.3
npm install -D @vitejs/plugin-react@^6.3.0 @types/react@^19.3.0 @types/react-dom@^19.3.0 jsdom@^31.0.1 typescript@^7.0.2 vite@^8.3.8 vitest@^5.1.1 @tauri-apps/cli@^2.12.6 @testing-library/react@latest @testing-library/dom@latest
```

Then set `scripts` in `package.json` to:

```json
"scripts": {
  "dev": "vite",
  "build": "tsc --noEmit && vite build",
  "test": "vitest run",
  "tauri": "tauri"
}
```

- [ ] **Step 2: Replace `vite.config.ts`**

```ts
/// <reference types="vitest/config" />
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: { target: "chrome105", outDir: "dist" },
  test: { environment: "jsdom", globals: true, setupFiles: ["src/test/setup.ts"] },
});
```

- [ ] **Step 3: Replace `tsconfig.json`**

```json
{
  "compilerOptions": {
    "target": "ES2022",
    "lib": ["ES2022", "DOM", "DOM.Iterable"],
    "module": "ESNext",
    "moduleResolution": "bundler",
    "jsx": "react-jsx",
    "strict": true,
    "noUnusedLocals": true,
    "noUnusedParameters": true,
    "noFallthroughCasesInSwitch": true,
    "noEmit": true,
    "skipLibCheck": true,
    "isolatedModules": true,
    "resolveJsonModule": true,
    "types": ["vitest/globals"]
  },
  "include": ["src", "vite.config.ts"]
}
```

- [ ] **Step 4: Replace `index.html`**

```html
<!doctype html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>Sweep</title>
  </head>
  <body>
    <div id="root"></div>
    <script type="module" src="/src/main.tsx"></script>
  </body>
</html>
```

- [ ] **Step 5: Delete the old frontend**

```bash
git rm -r -q src/main.ts src/state.ts src/styles.css src/views src/assets
```

- [ ] **Step 6: Create `src/test/setup.ts`**

```ts
// jsdom has no ResizeObserver; the virtualizer needs one. It looks it up on
// `document.defaultView`, which may differ from `globalThis`: set both.
class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}
for (const w of [globalThis, document.defaultView] as unknown as ({ ResizeObserver?: unknown } | null)[]) {
  if (w) w.ResizeObserver ??= ResizeObserverStub;
}
```

- [ ] **Step 7: Create `src/components/Titlebar.tsx`**

```tsx
import { getCurrentWindow } from "@tauri-apps/api/window";

export function Titlebar() {
  const w = getCurrentWindow();
  return (
    <div className="titlebar" data-tauri-drag-region>
      <span className="titlebar-name" data-tauri-drag-region>
        Sweep
      </span>
      <div className="titlebar-controls">
        <button aria-label="Minimize" onClick={() => void w.minimize()}>
          &#x2013;
        </button>
        <button aria-label="Maximize" onClick={() => void w.toggleMaximize()}>
          &#x25A1;
        </button>
        <button aria-label="Close" className="titlebar-close" onClick={() => void w.close()}>
          &#x2715;
        </button>
      </div>
    </div>
  );
}
```

- [ ] **Step 8: Create `src/App.tsx` (temporary body; Task 17 replaces it)**

```tsx
import { Titlebar } from "./components/Titlebar";

export function App() {
  return (
    <div className="app">
      <Titlebar />
      <main className="main">Sweep</main>
    </div>
  );
}
```

- [ ] **Step 9: Create `src/main.tsx`**

```tsx
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./app.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
```

- [ ] **Step 10: Create `src/app.css`**

```css
:root {
  --bg: #1e1f22;
  --panel: #2b2d31;
  --row: #26282c;
  --line: #3a3d43;
  --text: #e6e6e6;
  --muted: #9a9ca3;
  --accent: #4f8cff;
  --danger: #e5534b;
  --warn: #d29922;
  --ok: #3fb950;
  font-family: "Segoe UI", system-ui, sans-serif;
  font-size: 13px;
  color: var(--text);
  background: var(--bg);
}
* { box-sizing: border-box; }
html, body, #root { margin: 0; height: 100%; }
button {
  font: inherit; color: var(--text); background: var(--panel);
  border: 1px solid var(--line); border-radius: 6px; padding: 6px 12px; cursor: pointer;
}
button:hover { border-color: var(--muted); }
button:disabled { opacity: 0.5; cursor: default; }
button.primary { background: var(--accent); border-color: var(--accent); color: #fff; }
button.danger { background: var(--danger); border-color: var(--danger); color: #fff; }
input, textarea {
  font: inherit; color: var(--text); background: var(--bg);
  border: 1px solid var(--line); border-radius: 6px; padding: 6px;
}

.app { display: flex; flex-direction: column; height: 100%; }
.titlebar { display: flex; align-items: center; height: 34px; padding-left: 12px; background: var(--panel); user-select: none; }
.titlebar-name { flex: 1; font-weight: 600; }
.titlebar-controls button { border: 0; border-radius: 0; background: transparent; width: 44px; height: 34px; padding: 0; }
.titlebar-controls button:hover { background: var(--line); }
.titlebar-controls .titlebar-close:hover { background: var(--danger); }
.main { flex: 1; display: flex; flex-direction: column; min-height: 0; }

.summary { display: flex; align-items: center; gap: 16px; padding: 14px 16px; border-bottom: 1px solid var(--line); }
.summary-figure { display: flex; flex-direction: column; }
.summary-figure strong { font-size: 20px; }
.summary-figure span { color: var(--muted); }
.summary-spacer { flex: 1; }
.toolbar { display: flex; align-items: center; gap: 8px; padding: 8px 16px; color: var(--muted); }
.toolbar .active { border-color: var(--accent); }

.list { flex: 1; overflow: auto; }
.group-row, .item-row { display: flex; align-items: center; gap: 10px; height: 100%; padding: 0 16px; }
.group-row { background: var(--panel); font-weight: 600; }
.item-row { border-bottom: 1px solid var(--row); }
.item-row.ineligible { color: var(--muted); }
.item-main { flex: 1; min-width: 0; display: flex; flex-direction: column; }
.item-main .sub { color: var(--muted); font-size: 11px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.size { width: 90px; text-align: right; font-variant-numeric: tabular-nums; }
.age { width: 110px; color: var(--muted); }
.badge { width: 130px; font-size: 11px; }
.badge.clean { color: var(--ok); }
.badge.dirty { color: var(--warn); }
.badge.unknown { color: var(--danger); }
.badge.noGit { color: var(--muted); }

.footer { display: flex; gap: 16px; padding: 8px 16px; border-top: 1px solid var(--line); color: var(--muted); }
.error { color: var(--danger); padding: 8px 16px; }

.modal-backdrop { position: fixed; inset: 0; background: rgba(0, 0, 0, 0.55); display: flex; align-items: center; justify-content: center; z-index: 10; }
.modal { background: var(--panel); border: 1px solid var(--line); border-radius: 10px; padding: 20px; width: 460px; max-height: 80vh; overflow: auto; }
.modal h2 { margin: 0 0 8px; }
.modal ul { padding-left: 18px; }
.modal-actions { display: flex; justify-content: flex-end; gap: 8px; margin-top: 16px; }
.modal label { display: block; margin-top: 12px; color: var(--muted); }
.modal textarea { width: 100%; min-height: 70px; }
.roots li { display: flex; justify-content: space-between; gap: 8px; margin: 4px 0; }

.context-menu { position: fixed; background: var(--panel); border: 1px solid var(--line); border-radius: 6px; padding: 4px; z-index: 20; display: flex; flex-direction: column; }
.context-menu button { border: 0; text-align: left; background: transparent; }
.context-menu button:hover { background: var(--line); }
```

- [ ] **Step 11: Type-check and build**

Run: `npm run build`
Expected: `tsc` passes and Vite writes `dist/`.

- [ ] **Step 12: Commit**

```bash
git add -A package.json package-lock.json vite.config.ts tsconfig.json index.html src
git commit -m "feat: switch frontend to React 19 with Vitest"
```

---

### Task 15: Frontend data layer (api, format, selection, grouping, batching)

**Files:** Rewrite `src/api.ts`; modify `src/format.ts`; create `src/clean/selection.ts`, `src/clean/grouping.ts`, `src/clean/batch.ts` and their `.test.ts` files.

- [ ] **Step 1: Replace `src/api.ts`**

```ts
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type GitBadge = "clean" | "dirty" | "noGit" | "unknown";

export interface Candidate {
  id: string;
  kind: "projectFolder";
  path: string;
  folder: string;
  project: string;
  size: number | null;
  badge: GitBadge;
  lastTouched: number | null;
  eligible: boolean;
  reason: string | null;
  note: string | null;
  preTicked: boolean;
  tickReason: string | null;
  canonical: string;
}

export interface ScanResult {
  scanId: string;
  startedAt: number;
  finishedAt: number | null;
  candidates: Candidate[];
  skippedDirs: number;
  cancelled: boolean;
}

export interface Settings {
  roots: string[];
  nameExclusions: string[];
  pathExclusions: string[];
  ageDays: number;
  dryRun: boolean;
}

export type CleanOutcome =
  | { status: "freed"; bytes: number }
  | { status: "partial"; freed: number; reason: string }
  | { status: "failed"; reason: string }
  | { status: "skipped"; reason: string }
  | { status: "dryRun"; bytes: number };

export interface CleanItemResult {
  id: string;
  outcome: CleanOutcome;
}

export interface CandidateFound {
  scanId: string;
  candidate: Candidate;
}
export interface CandidateSized {
  scanId: string;
  id: string;
  size: number;
  note: string | null;
}
export interface ScanDone {
  scanId: string;
  skippedDirs: number;
  cancelled: boolean;
}

export const api = {
  scanStart: (scanId: string) => invoke<void>("scan_start", { scanId }),
  scanCancel: () => invoke<void>("scan_cancel"),
  getResults: () => invoke<ScanResult | null>("get_results"),
  clean: (scanId: string, ids: string[], dryRun: boolean) =>
    invoke<CleanItemResult[]>("clean", { scanId, ids, dryRun }),
  getSettings: () => invoke<Settings>("get_settings"),
  setSettings: (settings: Settings) => invoke<void>("set_settings", { settings }),
  reveal: (path: string) => invoke<void>("open_in_explorer", { path }),
  listDrives: () => invoke<{ name: string; total: number; free: number }[]>("list_drives"),
};

const on =
  <T,>(name: string) =>
  (cb: (payload: T) => void): Promise<UnlistenFn> =>
    listen<T>(name, (e) => cb(e.payload));

export const events = {
  onFound: on<CandidateFound>("candidate-found"),
  onSized: on<CandidateSized>("candidate-sized"),
  onDone: on<ScanDone>("scan-done"),
  onCleanProgress: on<CleanItemResult>("clean-progress"),
};
```

- [ ] **Step 2: Append to `src/format.ts`**

```ts
/** "today", "3 days ago", "5 months ago", "2 years ago". Times in seconds. */
export function timeAgo(then: number, now: number): string {
  const days = Math.floor((now - then) / 86_400);
  if (days < 1) return "today";
  if (days < 60) return `${days} day${days === 1 ? "" : "s"} ago`;
  const months = Math.floor(days / 30);
  if (months < 24) return `${months} months ago`;
  return `${Math.floor(days / 365)} years ago`;
}
```

- [ ] **Step 3: Write the failing tests**

`src/clean/testData.ts`:

```ts
import type { Candidate } from "../api";

export function cand(over: Partial<Candidate> & { id: string }): Candidate {
  return {
    kind: "projectFolder",
    path: over.id,
    folder: "node_modules",
    project: "C:\\p",
    size: 100,
    badge: "clean",
    lastTouched: 0,
    eligible: true,
    reason: null,
    note: null,
    preTicked: false,
    tickReason: null,
    canonical: over.id,
    ...over,
  };
}
```

`src/clean/selection.test.ts`:

```ts
import { initialSelection, toggle, setMany, selectedBytes } from "./selection";
import { cand } from "./testData";

const a = cand({ id: "a", preTicked: true, size: 10 });
const b = cand({ id: "b", preTicked: false, size: 20 });
const x = cand({ id: "x", eligible: false, preTicked: true, size: 99 });

test("initial selection is the eligible pre-ticked items", () => {
  expect([...initialSelection([a, b, x])]).toEqual(["a"]);
});

test("ineligible items can't be ticked", () => {
  expect(toggle(new Set(), x).has("x")).toBe(false);
  expect(toggle(new Set(), b).has("b")).toBe(true);
  expect(toggle(new Set(["a"]), a).has("a")).toBe(false);
});

test("setMany only touches eligible items", () => {
  expect([...setMany(new Set(), [a, b, x], true)].sort()).toEqual(["a", "b"]);
  expect([...setMany(new Set(["a", "b"]), [a, b, x], false)]).toEqual([]);
});

test("selectedBytes sums selected sizes", () => {
  expect(selectedBytes(new Set(["a", "b"]), [a, b, x])).toBe(30);
});
```

`src/clean/grouping.test.ts`:

```ts
import { groupCandidates, flatten, totals } from "./grouping";
import { cand } from "./testData";

const items = [
  cand({ id: "1", project: "C:\\a", folder: "node_modules", size: 5 }),
  cand({ id: "2", project: "C:\\a", folder: "dist", size: 1 }),
  cand({ id: "3", project: "C:\\b", folder: "node_modules", size: 50 }),
  cand({ id: "4", project: "C:\\b", folder: "target", size: null }),
  cand({ id: "5", project: "C:\\c", folder: "target", size: 7, eligible: false }),
];

test("groups by project, largest group first, items by size", () => {
  const g = groupCandidates(items, "project");
  expect(g.map((x) => x.key)).toEqual(["C:\\b", "C:\\c", "C:\\a"]);
  expect(g[0].total).toBe(50);
  expect(g[2].candidates.map((c) => c.id)).toEqual(["1", "2"]);
});

test("groups by kind case-insensitively", () => {
  const g = groupCandidates(
    [...items, cand({ id: "6", folder: "Node_Modules", size: 1 })],
    "kind",
  );
  const nm = g.find((x) => x.key === "node_modules")!;
  expect(nm.candidates).toHaveLength(3);
  expect(nm.total).toBe(56);
});

test("flatten puts each group header before its items", () => {
  const rows = flatten(groupCandidates(items, "project"));
  expect(rows[0]).toMatchObject({ type: "group" });
  expect(rows).toHaveLength(3 + items.length);
});

test("reclaimable counts eligible sized items only", () => {
  const t = totals(items, new Set(["1", "5"]));
  expect(t.reclaimable).toBe(56);
  expect(t.selected).toBe(5);
  expect(t.count).toBe(5);
});
```

`src/clean/batch.test.ts`:

```ts
import { createBatcher, applySized } from "./batch";
import { cand } from "./testData";

test("batches pushes and applies once per window", () => {
  vi.useFakeTimers();
  const apply = vi.fn();
  const b = createBatcher<number>(apply, 100);
  b.push(1);
  b.push(2);
  b.push(3);
  expect(apply).not.toHaveBeenCalled();
  vi.advanceTimersByTime(100);
  expect(apply).toHaveBeenCalledTimes(1);
  expect(apply).toHaveBeenCalledWith([1, 2, 3]);
  b.push(4);
  b.flush();
  expect(apply).toHaveBeenLastCalledWith([4]);
  b.dispose();
  vi.useRealTimers();
});

test("applySized sets sizes and notes by id", () => {
  const r = {
    scanId: "s",
    startedAt: 0,
    finishedAt: null,
    skippedDirs: 0,
    cancelled: false,
    candidates: [cand({ id: "a", size: null }), cand({ id: "b", size: null })],
  };
  const next = applySized(r, [{ scanId: "s", id: "b", size: 42, note: "n" }]);
  expect(next.candidates[1].size).toBe(42);
  expect(next.candidates[1].note).toBe("n");
  expect(next.candidates[0].size).toBeNull();
});
```

- [ ] **Step 4: Run to verify failure**

Run: `npm test`
Expected: FAIL — modules `./selection`, `./grouping`, `./batch` not found.

- [ ] **Step 5: Implement `src/clean/selection.ts`**

```ts
import type { Candidate } from "../api";

export function initialSelection(cands: Candidate[]): Set<string> {
  return new Set(cands.filter((c) => c.eligible && c.preTicked).map((c) => c.id));
}

export function toggle(sel: ReadonlySet<string>, c: Candidate): Set<string> {
  const next = new Set(sel);
  if (!c.eligible) return next;
  if (next.has(c.id)) next.delete(c.id);
  else next.add(c.id);
  return next;
}

export function setMany(sel: ReadonlySet<string>, cands: Candidate[], on: boolean): Set<string> {
  const next = new Set(sel);
  for (const c of cands) {
    if (!c.eligible) continue;
    if (on) next.add(c.id);
    else next.delete(c.id);
  }
  return next;
}

export function selectedBytes(sel: ReadonlySet<string>, cands: Candidate[]): number {
  return cands.reduce((s, c) => (c.eligible && sel.has(c.id) ? s + (c.size ?? 0) : s), 0);
}
```

- [ ] **Step 6: Implement `src/clean/grouping.ts`**

```ts
import type { Candidate } from "../api";
import { selectedBytes } from "./selection";

export type GroupBy = "project" | "kind";

export interface Group {
  key: string;
  label: string;
  candidates: Candidate[];
  total: number;
}

export type Row = { type: "group"; group: Group } | { type: "item"; candidate: Candidate };

const bySizeDesc = (a: Candidate, b: Candidate) => (b.size ?? 0) - (a.size ?? 0);

export function groupCandidates(cands: Candidate[], by: GroupBy): Group[] {
  const map = new Map<string, Group>();
  for (const c of cands) {
    const key = by === "project" ? c.project : c.folder.toLowerCase();
    let g = map.get(key);
    if (!g) {
      g = { key, label: by === "project" ? c.project : key, candidates: [], total: 0 };
      map.set(key, g);
    }
    g.candidates.push(c);
    g.total += c.size ?? 0;
  }
  const groups = [...map.values()];
  for (const g of groups) g.candidates.sort(bySizeDesc);
  return groups.sort((a, b) => b.total - a.total);
}

export function flatten(groups: Group[]): Row[] {
  const rows: Row[] = [];
  for (const group of groups) {
    rows.push({ type: "group", group });
    for (const candidate of group.candidates) rows.push({ type: "item", candidate });
  }
  return rows;
}

export function totals(cands: Candidate[], sel: ReadonlySet<string>) {
  return {
    reclaimable: cands.reduce((s, c) => (c.eligible ? s + (c.size ?? 0) : s), 0),
    selected: selectedBytes(sel, cands),
    count: cands.length,
  };
}
```

- [ ] **Step 7: Implement `src/clean/batch.ts`**

```ts
import type { CandidateSized, ScanResult } from "../api";

export interface Batcher<T> {
  push(item: T): void;
  flush(): void;
  dispose(): void;
}

/** Collects items and applies them at most once per `ms`. */
export function createBatcher<T>(apply: (items: T[]) => void, ms: number): Batcher<T> {
  let buf: T[] = [];
  let timer: ReturnType<typeof setTimeout> | null = null;
  const flush = () => {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    if (!buf.length) return;
    const items = buf;
    buf = [];
    apply(items);
  };
  return {
    push(item) {
      buf.push(item);
      if (!timer) timer = setTimeout(flush, ms);
    },
    flush,
    dispose() {
      if (timer) clearTimeout(timer);
      timer = null;
      buf = [];
    },
  };
}

export function applySized(r: ScanResult, updates: CandidateSized[]): ScanResult {
  const byId = new Map(updates.map((u) => [u.id, u]));
  return {
    ...r,
    candidates: r.candidates.map((c) => {
      const u = byId.get(c.id);
      return u ? { ...c, size: u.size, note: u.note ?? c.note } : c;
    }),
  };
}
```

- [ ] **Step 8: Run to verify pass**

Run: `npm test`
Expected: all tests in `selection`, `grouping`, `batch` pass.

- [ ] **Step 9: Commit**

```bash
git add src/api.ts src/format.ts src/clean
git commit -m "feat: Clean tab data layer (api, selection, grouping, batching)"
```

---

### Task 16: Virtualized list, summary bar, confirm dialog

**Files:** Create `src/clean/SummaryBar.tsx`, `src/clean/CandidateList.tsx`, `src/clean/ConfirmDialog.tsx`, `src/clean/CandidateList.test.tsx`, `src/clean/ConfirmDialog.test.tsx`.

- [ ] **Step 1: Write the failing tests**

`src/clean/CandidateList.test.tsx`:

```tsx
import { render, screen } from "@testing-library/react";
import { CandidateList } from "./CandidateList";
import { SummaryBar } from "./SummaryBar";
import { flatten, groupCandidates, totals } from "./grouping";
import { cand } from "./testData";
import { humanSize } from "../format";

beforeAll(() => {
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, get: () => 600 });
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, get: () => 800 });
});

test("5,000 candidates: totals are exact and only visible rows render", () => {
  const items = Array.from({ length: 5000 }, (_, i) =>
    cand({ id: `c${i}`, project: `C:\\p${i % 50}`, size: 1_000_000, preTicked: i % 2 === 0 }),
  );
  const sel = new Set(items.filter((c) => c.preTicked).map((c) => c.id));
  const t = totals(items, sel);
  render(
    <>
      <SummaryBar reclaimable={t.reclaimable} selected={t.selected} count={t.count} />
      <CandidateList
        rows={flatten(groupCandidates(items, "project"))}
        groupBy="project"
        selection={sel}
        now={0}
        onToggle={() => {}}
        onToggleGroup={() => {}}
        onContextMenu={() => {}}
      />
    </>,
  );
  expect(screen.getByTestId("reclaimable").textContent).toBe(humanSize(5000 * 1_000_000));
  expect(screen.getByTestId("selected").textContent).toBe(humanSize(2500 * 1_000_000));
  const rendered = document.querySelectorAll("[data-row]").length;
  expect(rendered).toBeGreaterThan(0);
  expect(rendered).toBeLessThan(100);
});

test("ineligible rows have a disabled checkbox and show the reason", () => {
  const items = [cand({ id: "x", eligible: false, reason: "Git tracks files in this folder" })];
  render(
    <CandidateList
      rows={flatten(groupCandidates(items, "project"))}
      groupBy="project"
      selection={new Set()}
      now={0}
      onToggle={() => {}}
      onToggleGroup={() => {}}
      onContextMenu={() => {}}
    />,
  );
  const box = screen.getByRole("checkbox", { name: "node_modules" }) as HTMLInputElement;
  expect(box.disabled).toBe(true);
  expect(screen.getByText("Git tracks files in this folder")).toBeTruthy();
});
```

`src/clean/ConfirmDialog.test.tsx`:

```tsx
import { render, screen, fireEvent } from "@testing-library/react";
import { ConfirmDialog } from "./ConfirmDialog";
import { cand } from "./testData";
import { humanSize } from "../format";

const items = [
  cand({ id: "a", folder: "node_modules", size: 3_000_000 }),
  cand({ id: "b", folder: "node_modules", size: 1_000_000 }),
  cand({ id: "c", folder: "target", size: 6_000_000 }),
];

test("shows total, count and per-kind breakdown", () => {
  render(<ConfirmDialog items={items} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByRole("heading").textContent).toContain(humanSize(10_000_000));
  expect(screen.getByText(/3 folders will be permanently deleted/)).toBeTruthy();
  expect(screen.getByText(`target: 1 · ${humanSize(6_000_000)}`)).toBeTruthy();
  expect(screen.getByText(`node_modules: 2 · ${humanSize(4_000_000)}`)).toBeTruthy();
});

test("dry run wording and confirm callback", () => {
  const ok = vi.fn();
  render(<ConfirmDialog items={items} dryRun onConfirm={ok} onCancel={() => {}} />);
  expect(screen.getByText(/nothing will be deleted/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Run dry run" }));
  expect(ok).toHaveBeenCalled();
});
```

- [ ] **Step 2: Run to verify failure**

Run: `npm test`
Expected: FAIL — components not found.

- [ ] **Step 3: Implement `src/clean/SummaryBar.tsx`**

```tsx
import type { ReactNode } from "react";
import { humanSize } from "../format";

export function SummaryBar(props: { reclaimable: number; selected: number; count: number; children?: ReactNode }) {
  return (
    <div className="summary">
      <div className="summary-figure">
        <strong data-testid="reclaimable">{humanSize(props.reclaimable)}</strong>
        <span>reclaimable in {props.count} folders</span>
      </div>
      <div className="summary-figure">
        <strong data-testid="selected">{humanSize(props.selected)}</strong>
        <span>selected</span>
      </div>
      <div className="summary-spacer" />
      {props.children}
    </div>
  );
}
```

- [ ] **Step 4: Implement `src/clean/CandidateList.tsx`**

```tsx
import { useRef } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import type { Candidate, GitBadge } from "../api";
import type { GroupBy, Row } from "./grouping";
import { humanSize, timeAgo } from "../format";

const BADGE: Record<GitBadge, string> = {
  clean: "git clean",
  dirty: "uncommitted changes",
  noGit: "no git",
  unknown: "git unknown",
};

interface Props {
  rows: Row[];
  groupBy: GroupBy;
  selection: ReadonlySet<string>;
  now: number;
  onToggle: (c: Candidate) => void;
  onToggleGroup: (cands: Candidate[], on: boolean) => void;
  onContextMenu: (c: Candidate, x: number, y: number) => void;
}

export function CandidateList({ rows, groupBy, selection, now, onToggle, onToggleGroup, onContextMenu }: Props) {
  const parentRef = useRef<HTMLDivElement>(null);
  const v = useVirtualizer({
    count: rows.length,
    getScrollElement: () => parentRef.current,
    estimateSize: (i) => (rows[i].type === "group" ? 34 : 44),
    overscan: 8,
  });

  return (
    <div ref={parentRef} className="list">
      <div style={{ height: v.getTotalSize(), position: "relative" }}>
        {v.getVirtualItems().map((item) => {
          const row = rows[item.index];
          return (
            <div
              key={item.key}
              data-row
              style={{
                position: "absolute",
                top: 0,
                left: 0,
                width: "100%",
                height: item.size,
                transform: `translateY(${item.start}px)`,
              }}
            >
              {row.type === "group" ? (
                <GroupRow
                  label={row.group.label}
                  total={row.group.total}
                  cands={row.group.candidates}
                  selection={selection}
                  onToggleGroup={onToggleGroup}
                />
              ) : (
                <ItemRow
                  c={row.candidate}
                  groupBy={groupBy}
                  checked={selection.has(row.candidate.id)}
                  now={now}
                  onToggle={onToggle}
                  onContextMenu={onContextMenu}
                />
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}

function GroupRow(props: {
  label: string;
  total: number;
  cands: Candidate[];
  selection: ReadonlySet<string>;
  onToggleGroup: (cands: Candidate[], on: boolean) => void;
}) {
  const eligible = props.cands.filter((c) => c.eligible);
  const all = eligible.length > 0 && eligible.every((c) => props.selection.has(c.id));
  return (
    <div className="group-row">
      <input
        type="checkbox"
        aria-label={`All in ${props.label}`}
        checked={all}
        disabled={eligible.length === 0}
        onChange={() => props.onToggleGroup(props.cands, !all)}
      />
      <span className="item-main">{props.label}</span>
      <span className="size">{humanSize(props.total)}</span>
    </div>
  );
}

function ItemRow(props: {
  c: Candidate;
  groupBy: GroupBy;
  checked: boolean;
  now: number;
  onToggle: (c: Candidate) => void;
  onContextMenu: (c: Candidate, x: number, y: number) => void;
}) {
  const { c } = props;
  const title = props.groupBy === "project" ? c.folder : c.project;
  const sub = c.reason ?? c.note ?? c.tickReason ?? (props.groupBy === "project" ? c.path : c.folder);
  return (
    <div
      className={`item-row${c.eligible ? "" : " ineligible"}`}
      onContextMenu={(e) => {
        e.preventDefault();
        props.onContextMenu(c, e.clientX, e.clientY);
      }}
    >
      <input
        type="checkbox"
        aria-label={title}
        checked={props.checked}
        disabled={!c.eligible}
        onChange={() => props.onToggle(c)}
      />
      <div className="item-main">
        <span>{title}</span>
        <span className="sub">{sub}</span>
      </div>
      <span className="age">{c.lastTouched == null ? "" : timeAgo(c.lastTouched, props.now)}</span>
      <span className={`badge ${c.badge}`}>{BADGE[c.badge]}</span>
      <span className="size">{c.size == null ? "measuring…" : humanSize(c.size)}</span>
    </div>
  );
}
```

- [ ] **Step 5: Implement `src/clean/ConfirmDialog.tsx`**

```tsx
import type { Candidate } from "../api";
import { humanSize } from "../format";
import { groupCandidates } from "./grouping";

interface Props {
  items: Candidate[];
  dryRun: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

export function ConfirmDialog({ items, dryRun, onConfirm, onCancel }: Props) {
  const total = items.reduce((s, c) => s + (c.size ?? 0), 0);
  const kinds = groupCandidates(items, "kind");
  const n = items.length;
  return (
    <div className="modal-backdrop">
      <div className="modal" role="dialog" aria-label="Confirm reclaim">
        <h2>
          {dryRun ? "Dry run" : "Reclaim"} {humanSize(total)}
        </h2>
        <p>
          {n} {n === 1 ? "folder" : "folders"}{" "}
          {dryRun
            ? "will be checked; nothing will be deleted."
            : "will be permanently deleted. They can be rebuilt, but not restored."}
        </p>
        <ul>
          {kinds.map((g) => (
            <li key={g.key}>{`${g.label}: ${g.candidates.length} · ${humanSize(g.total)}`}</li>
          ))}
        </ul>
        <div className="modal-actions">
          <button onClick={onCancel}>Cancel</button>
          <button className={dryRun ? "primary" : "danger"} onClick={onConfirm}>
            {dryRun ? "Run dry run" : "Delete permanently"}
          </button>
        </div>
      </div>
    </div>
  );
}
```

- [ ] **Step 6: Run to verify pass**

Run: `npm test`
Expected: all pass. If the 5,000-row test renders 0 rows, check that `@tanstack/react-virtual` reads `offsetHeight`/`offsetWidth` in this version; if it reads `getBoundingClientRect`, stub that in `beforeAll` instead (return `{ width: 800, height: 600, top: 0, left: 0, bottom: 600, right: 800, x: 0, y: 0, toJSON() {} }`).

- [ ] **Step 7: Commit**

```bash
git add src/clean
git commit -m "feat: virtualized candidate list, summary bar, confirm dialog"
```

---

### Task 17: Scan hook, settings, context menu, Clean view

**Files:** Create `src/clean/useScan.ts`, `src/clean/SettingsPanel.tsx`, `src/clean/ContextMenu.tsx`, `src/clean/CleanView.tsx`; modify `src/App.tsx`.

- [ ] **Step 1: Create `src/clean/useScan.ts`**

```ts
import { useCallback, useEffect, useRef, useState } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { api, events, type Candidate, type CandidateFound, type CandidateSized, type ScanResult } from "../api";
import { applySized, createBatcher } from "./batch";
import { initialSelection, setMany, toggle } from "./selection";

const STALE_SECS = 24 * 3600;

export function useScan() {
  const [result, setResult] = useState<ScanResult | null>(null);
  const [selection, setSelection] = useState<Set<string>>(() => new Set());
  const [scanning, setScanning] = useState(false);
  const scanId = useRef<string | null>(null);

  const reload = useCallback(async () => {
    const r = await api.getResults();
    setResult(r);
    if (r) {
      // Keep the user's ticks, but drop items that vanished or became ineligible
      // (e.g. a git repository was found inside while sizing).
      const ok = new Set(r.candidates.filter((c) => c.eligible).map((c) => c.id));
      setSelection((prev) => new Set([...prev].filter((id) => ok.has(id))));
    }
    return r;
  }, []);

  const start = useCallback(async () => {
    const id = crypto.randomUUID();
    scanId.current = id;
    setScanning(true);
    setSelection(new Set());
    setResult({
      scanId: id,
      startedAt: Math.floor(Date.now() / 1000),
      finishedAt: null,
      candidates: [],
      skippedDirs: 0,
      cancelled: false,
    });
    try {
      await api.scanStart(id);
    } catch (e) {
      scanId.current = null;
      setScanning(false);
      throw e;
    }
  }, []);

  useEffect(() => {
    let disposed = false;
    const found = createBatcher<CandidateFound>((items) => {
      const cands = items.map((i) => i.candidate);
      setResult((r) => r && { ...r, candidates: [...r.candidates, ...cands] });
      setSelection((s) => {
        const next = new Set(s);
        for (const c of cands) if (c.eligible && c.preTicked) next.add(c.id);
        return next;
      });
    }, 100);
    const sized = createBatcher<CandidateSized>((items) => setResult((r) => r && applySized(r, items)), 100);
    const offs: Promise<UnlistenFn>[] = [
      events.onFound((e) => {
        if (e.scanId === scanId.current) found.push(e);
      }),
      events.onSized((e) => {
        if (e.scanId === scanId.current) sized.push(e);
      }),
      events.onDone((e) => {
        if (e.scanId !== scanId.current) return;
        found.flush();
        sized.flush();
        setScanning(false);
        void reload();
      }),
    ];
    void (async () => {
      const r = await api.getResults();
      if (disposed) return;
      if (r) {
        scanId.current = r.scanId;
        setResult(r);
        setSelection(initialSelection(r.candidates));
      }
      const stale = !r || !r.finishedAt || Date.now() / 1000 - r.finishedAt > STALE_SECS;
      if (stale) await start().catch(() => {});
    })();
    return () => {
      disposed = true;
      found.dispose();
      sized.dispose();
      offs.forEach((p) => void p.then((off) => off()));
    };
  }, [reload, start]);

  return {
    result,
    selection,
    scanning,
    start,
    reload,
    cancel: () => api.scanCancel(),
    toggle: (c: Candidate) => setSelection((s) => toggle(s, c)),
    setGroup: (cands: Candidate[], on: boolean) => setSelection((s) => setMany(s, cands, on)),
    markExcluded: (id: string) => {
      setResult(
        (r) =>
          r && {
            ...r,
            candidates: r.candidates.map((c) =>
              c.id === id ? { ...c, eligible: false, preTicked: false, reason: "Excluded by you" } : c,
            ),
          },
      );
      setSelection((s) => {
        const next = new Set(s);
        next.delete(id);
        return next;
      });
    },
  };
}
```

- [ ] **Step 2: Create `src/clean/SettingsPanel.tsx`**

```tsx
import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, type Settings } from "../api";

const lines = (t: string) =>
  t
    .split("\n")
    .map((x) => x.trim())
    .filter(Boolean);

export function SettingsPanel({ onClose }: { onClose: (saved: Settings | null) => void }) {
  const [s, setS] = useState<Settings | null>(null);
  const [names, setNames] = useState("");
  const [paths, setPaths] = useState("");

  useEffect(() => {
    void api.getSettings().then((v) => {
      setS(v);
      setNames(v.nameExclusions.join("\n"));
      setPaths(v.pathExclusions.join("\n"));
    });
  }, []);
  if (!s) return null;

  async function addRoot() {
    const dir = await open({ directory: true, multiple: false });
    if (typeof dir === "string" && s) setS({ ...s, roots: [...s.roots, dir] });
  }

  async function save() {
    if (!s) return;
    const next: Settings = { ...s, nameExclusions: lines(names), pathExclusions: lines(paths) };
    await api.setSettings(next);
    onClose(next);
  }

  return (
    <div className="modal-backdrop">
      <div className="modal" role="dialog" aria-label="Settings">
        <h2>Settings</h2>
        <label>Folders to scan</label>
        <ul className="roots">
          {s.roots.map((r) => (
            <li key={r}>
              <span>{r}</span>
              <button onClick={() => setS({ ...s, roots: s.roots.filter((x) => x !== r) })}>Remove</button>
            </li>
          ))}
        </ul>
        <button onClick={() => void addRoot()}>Add folder…</button>{" "}
        <button
          onClick={() =>
            void api.listDrives().then((ds) =>
              setS({ ...s, roots: [...new Set([...s.roots, ...ds.map((d) => d.name)])] }),
            )
          }
        >
          Add all drives
        </button>
        <label htmlFor="age">Pre-tick projects untouched for (days)</label>
        <input
          id="age"
          type="number"
          min={1}
          value={s.ageDays}
          onChange={(e) => setS({ ...s, ageDays: Math.max(1, Number(e.target.value) || 1) })}
        />
        <label htmlFor="names">Never sweep folders named (one per line, * and ? allowed)</label>
        <textarea id="names" value={names} onChange={(e) => setNames(e.target.value)} />
        <label htmlFor="paths">Never sweep anything under these paths (one per line)</label>
        <textarea id="paths" value={paths} onChange={(e) => setPaths(e.target.value)} />
        <label>
          <input type="checkbox" checked={s.dryRun} onChange={(e) => setS({ ...s, dryRun: e.target.checked })} /> Dry
          run: log what would be deleted, delete nothing
        </label>
        <div className="modal-actions">
          <button onClick={() => onClose(null)}>Cancel</button>
          <button className="primary" onClick={() => void save()}>
            Save
          </button>
        </div>
      </div>
    </div>
  );
}
```

- [ ] **Step 3: Create `src/clean/ContextMenu.tsx`**

```tsx
import { useEffect } from "react";
import type { Candidate } from "../api";

interface Props {
  c: Candidate;
  x: number;
  y: number;
  onReveal: (c: Candidate) => void;
  onNever: (c: Candidate) => void;
  onClose: () => void;
}

export function ContextMenu({ c, x, y, onReveal, onNever, onClose }: Props) {
  useEffect(() => {
    const close = () => onClose();
    window.addEventListener("click", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("blur", close);
    };
  }, [onClose]);
  return (
    <div className="context-menu" style={{ left: x, top: y }} role="menu">
      <button role="menuitem" onClick={() => onReveal(c)}>
        Reveal in Explorer
      </button>
      <button role="menuitem" onClick={() => onNever(c)}>
        Never sweep this
      </button>
    </div>
  );
}
```

- [ ] **Step 4: Create `src/clean/CleanView.tsx`**

```tsx
import { useCallback, useEffect, useMemo, useState } from "react";
import { api, events, type Candidate, type CleanItemResult, type Settings } from "../api";
import { humanSize, timeAgo } from "../format";
import { CandidateList } from "./CandidateList";
import { ConfirmDialog } from "./ConfirmDialog";
import { ContextMenu } from "./ContextMenu";
import { flatten, groupCandidates, totals, type GroupBy } from "./grouping";
import { SettingsPanel } from "./SettingsPanel";
import { SummaryBar } from "./SummaryBar";
import { useScan } from "./useScan";

function freedOf(r: CleanItemResult): number {
  const o = r.outcome;
  if (o.status === "freed" || o.status === "dryRun") return o.bytes;
  if (o.status === "partial") return o.freed;
  return 0;
}

export function CleanView() {
  const scan = useScan();
  const [groupBy, setGroupBy] = useState<GroupBy>("project");
  const [settings, setSettings] = useState<Settings | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [cleaning, setCleaning] = useState<{ done: number; total: number } | null>(null);
  const [summary, setSummary] = useState<CleanItemResult[] | null>(null);
  const [menu, setMenu] = useState<{ c: Candidate; x: number; y: number } | null>(null);
  const [showSettings, setShowSettings] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    void api.getSettings().then(setSettings);
  }, []);

  const now = Math.floor(Date.now() / 1000);
  const cands = scan.result?.candidates ?? [];
  const rows = useMemo(() => flatten(groupCandidates(cands, groupBy)), [cands, groupBy]);
  const t = useMemo(() => totals(cands, scan.selection), [cands, scan.selection]);
  const selected = useMemo(() => cands.filter((c) => scan.selection.has(c.id)), [cands, scan.selection]);
  const closeMenu = useCallback(() => setMenu(null), []);

  // Re-read settings so the dialog shows the mode that will actually run.
  async function openConfirm() {
    setSettings(await api.getSettings());
    setConfirming(true);
  }

  async function reclaim() {
    setConfirming(false);
    if (!scan.result || !settings) return;
    setSummary(null);
    setError(null);
    setCleaning({ done: 0, total: selected.length });
    const off = await events.onCleanProgress(() => setCleaning((p) => p && { ...p, done: p.done + 1 }));
    try {
      setSummary(await api.clean(scan.result.scanId, selected.map((c) => c.id), settings.dryRun));
      await scan.reload();
    } catch (e) {
      setError(String(e));
    } finally {
      off();
      setCleaning(null);
    }
  }

  async function neverSweep(c: Candidate) {
    setMenu(null);
    const s = await api.getSettings();
    await api.setSettings({ ...s, pathExclusions: [...s.pathExclusions, c.path] });
    scan.markExcluded(c.id);
  }

  const busy = scan.scanning || cleaning !== null;
  const freed = summary?.reduce((s, r) => s + freedOf(r), 0) ?? 0;
  const problems = summary?.filter((r) => r.outcome.status !== "freed" && r.outcome.status !== "dryRun") ?? [];
  const wasDryRun = !!summary?.some((r) => r.outcome.status === "dryRun");

  return (
    <>
      <SummaryBar reclaimable={t.reclaimable} selected={t.selected} count={t.count}>
        {scan.scanning ? (
          <button onClick={() => void scan.cancel()}>Cancel scan</button>
        ) : (
          <button disabled={busy} onClick={() => void scan.start().catch((e) => setError(String(e)))}>
            Rescan
          </button>
        )}
        <button disabled={busy} onClick={() => setShowSettings(true)}>
          Settings
        </button>
        <button className="primary" disabled={busy || selected.length === 0} onClick={() => void openConfirm()}>
          {cleaning ? `Cleaning ${cleaning.done}/${cleaning.total}…` : `Reclaim ${humanSize(t.selected)}`}
        </button>
      </SummaryBar>

      <div className="toolbar">
        Group by
        <button className={groupBy === "project" ? "active" : ""} onClick={() => setGroupBy("project")}>
          Project
        </button>
        <button className={groupBy === "kind" ? "active" : ""} onClick={() => setGroupBy("kind")}>
          Kind
        </button>
        {settings?.dryRun && <span>Dry run is on: nothing will be deleted</span>}
      </div>

      {error && <div className="error">{error}</div>}
      {summary && (
        <div className="toolbar">
          {wasDryRun ? "Dry run: would free" : "Freed"} {humanSize(freed)} from {summary.length - problems.length}{" "}
          folders.
          {problems.map((r) => (
            <span key={r.id} title={r.id}>
              {r.outcome.status}: {"reason" in r.outcome ? r.outcome.reason : ""}
            </span>
          ))}
        </div>
      )}

      <CandidateList
        rows={rows}
        groupBy={groupBy}
        selection={scan.selection}
        now={now}
        onToggle={scan.toggle}
        onToggleGroup={scan.setGroup}
        onContextMenu={(c, x, y) => setMenu({ c, x, y })}
      />

      <div className="footer">
        <span>
          {scan.scanning
            ? `Scanning… ${cands.length} found`
            : scan.result?.finishedAt
              ? `Scanned ${timeAgo(scan.result.finishedAt, now)}`
              : ""}
        </span>
        {!!scan.result?.skippedDirs && <span>{scan.result.skippedDirs} folders couldn't be read</span>}
      </div>

      {confirming && (
        <ConfirmDialog
          items={selected}
          dryRun={settings?.dryRun ?? false}
          onConfirm={() => void reclaim()}
          onCancel={() => setConfirming(false)}
        />
      )}
      {showSettings && (
        <SettingsPanel
          onClose={(saved) => {
            setShowSettings(false);
            if (saved) setSettings(saved);
          }}
        />
      )}
      {menu && (
        <ContextMenu
          {...menu}
          onReveal={(c) => {
            setMenu(null);
            void api.reveal(c.path);
          }}
          onNever={(c) => void neverSweep(c)}
          onClose={closeMenu}
        />
      )}
    </>
  );
}
```

- [ ] **Step 5: Replace `src/App.tsx`**

```tsx
import { Titlebar } from "./components/Titlebar";
import { CleanView } from "./clean/CleanView";

// The Explore tab returns in build step 7.
export function App() {
  return (
    <div className="app">
      <Titlebar />
      <main className="main">
        <CleanView />
      </main>
    </div>
  );
}
```

- [ ] **Step 6: Type-check, test, build**

Run: `npm test` then `npm run build`
Expected: tests pass; build succeeds with no type errors.

- [ ] **Step 7: Commit**

```bash
git add src
git commit -m "feat: Clean view with scan hook, settings and row actions"
```

---

### Task 18: CI and README

**Files:** Create `.github/workflows/ci.yml`; modify `README.md`.

- [ ] **Step 1: Create `.github/workflows/ci.yml`**

```yaml
name: CI

on:
  push:
    branches: [master]
  pull_request:

concurrency:
  group: ci-${{ github.ref }}
  cancel-in-progress: ${{ github.ref != 'refs/heads/master' }}

jobs:
  check:
    runs-on: windows-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with:
          node-version: 24
          cache: npm
      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
        with:
          workspaces: "./src-tauri -> target"
      - run: npm ci
      - run: npm test
      - run: npm run build
      - name: Rust tests
        working-directory: src-tauri
        run: cargo test
```

- [ ] **Step 2: Replace `README.md`**

```markdown
# Sweep

A Windows app that finds everything your dev projects can rebuild — `node_modules`,
`target`, `.next`, `dist`, `build`, `.gradle`, `__pycache__`, `.venv` — and gives
the space back in one click.

## Safety

A folder is only offered when its project marker sits beside it (`package.json`,
`Cargo.toml`, …), it isn't a link, it isn't under a protected or tool folder, and
git tracks nothing inside it. Every check runs again just before deleting. Links
inside a deleted folder are removed as links; their targets are never touched.
Turn on **Dry run** in Settings to see what would be deleted without deleting.

## Develop

    npm install
    npm run tauri dev

Tests: `npm test` and `cd src-tauri && cargo test` (needs `git` on PATH).

## Design

See `docs/superpowers/specs/2026-11-24-sweep-design.md` and the plans in
`docs/superpowers/plans/`.
```

- [ ] **Step 3: Commit**

```bash
git add .github/workflows/ci.yml README.md
git commit -m "ci: checks workflow; README for Sweep"
```

---

### Task 19: Manual verification on the owner's machine

- [ ] **Step 1: Run the app in dev**

Run: `npm run tauri dev`
Expected: Sweep window opens; a scan of `%USERPROFILE%` starts; rows appear, then sizes fill in.

- [ ] **Step 2: Dry run against the repos folder**

In Settings: set roots to only `C:\Users\Patrick Ackom\Desktop\repos`, turn **Dry run** on, Save, Rescan. Expected:
- Recast's `src-tauri\target` appears (≈ 9.7 GB) under `recast`.
- No row under any `AppData`, `.vscode`, or inside another `node_modules`.
- Rows with uncommitted changes show "uncommitted changes" and are not ticked.
- Reclaim → dialog says "nothing will be deleted" → summary "Dry run: would free …".
- `%APPDATA%\Sweep\history.jsonl` has lines with `"dryRun":true`; no folder was deleted.

- [ ] **Step 3: Spot-check one size**

```powershell
(Get-ChildItem -LiteralPath "C:\Users\Patrick Ackom\Desktop\repos\recast\src-tauri\target" -Recurse -Force -File | Measure-Object Length -Sum).Sum / 1GB
```

Expected: within ~10% of Sweep's figure (Sweep counts allocated size and hard links once, so small differences are normal).

- [ ] **Step 4: One real clean of a throwaway project**

(Not under `%TEMP%`: that is inside the protected `AppData`.)

```powershell
$p = "C:\sweep-throwaway"; New-Item -ItemType Directory -Force "$p\node_modules\x" | Out-Null
Set-Content "$p\package.json" '{"name":"t","version":"1.0.0"}'
Set-Content "$p\node_modules\x\a.js" 'x'
```

Add `C:\sweep-throwaway` as a root, turn Dry run off, Rescan, untick everything except `C:\sweep-throwaway\node_modules`, Reclaim. Expected: freed summary, folder gone, `package.json` still there. Then delete `C:\sweep-throwaway` by hand.

- [ ] **Step 5: Report** what was observed, with any differences from the expectations above.
