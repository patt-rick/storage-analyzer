# Sweep — Design

**Date:** 2026-11-24
**Status:** Approved in brainstorming; adversarial review (Opus) folded in;
awaiting owner review
**Origin:** [`docs/sweep/IDEA.md`](../../sweep/IDEA.md). Builds on this repo
(`storage-analyzer`, design in `2026-06-08-storage-analyzer-design.md`).

## Purpose

A Windows tray app that finds everything a developer's machine can rebuild —
project build folders, package-manager caches, Docker data, Android emulators and
SDK leftovers — shows it grouped and sized with git context, and gives the space
back in one click, safely.

## Decisions taken

| Question | Decision |
|---|---|
| Repo | Evolve `storage-analyzer` into Sweep. Its scanner + views become the **Explore** tab; the new **Clean** tab is the default. |
| v1 sources | All four from IDEA.md: project folders, global caches, Docker, Android. |
| Delete mode | **Permanent by default**, guarded by the safety rules below. Recycle Bin is a setting. |
| Background | Autostart into the tray; one quiet rescan per day; toast past a threshold. |
| Platform | Windows only. OS-specific code lives behind `platform/` so macOS can follow. |
| Scanner | A dedicated candidate walker (stops descending at candidates). The existing full-tree scanner stays for Explore only. MFT reading rejected (admin + complexity). |
| Frontend | Port to React 19 + Vitest (Recast's setup). |
| Name | Sweep (working name; renaming the GitHub repo is the owner's call and not part of this work). |

## Out of scope (v1)

- macOS / Linux.
- Deleting anything automatically on a schedule — Sweep only reminds.
- User-defined junk rules (the rules table is code).
- Docker volumes, ever.
- The CI step-debugger idea in IDEA.md.

## Architecture

One Tauri 2 app. Rust backend modules (★ = existing, kept unchanged for Explore):

| Module | Responsibility |
|---|---|
| ★ `scan.rs`, `queries.rs`, `categories.rs`, `drives.rs` | Explore tab: full size tree, treemap, largest files, by-type. |
| ★ `exclude.rs` | Name-based exclusion rules; reused by the candidate walker. |
| `model.rs` | Extended with `Candidate`, `CleanResult`, `GitInfo` (existing types kept). |
| `sources/mod.rs` | `trait Source { fn id(&self) -> &str; fn kind(&self) -> Kind; fn detect(&self, ctx: &ScanCtx, tx: &Sender<Event>) -> Result<()>; fn clean(&self, c: &Candidate, mode: Mode) -> CleanResult; }` and the source registry. |
| `sources/project.rs` | Candidate walker + rules table. |
| `sources/caches.rs` | Global caches at fixed, env-derived paths. |
| `sources/docker.rs` | Docker images, build cache, stopped containers via the `docker` CLI. |
| `sources/android.rs` | AVDs and SDK leftovers. |
| `size.rs` | Size-only parallel walk (allocated size, hard links counted once). |
| `safety.rs` | Every eligibility check; called at scan time **and** immediately before deleting. |
| `git.rs` | Innermost repo root, tracked/ignored checks, status, last commit date; cached per repo root per scan. |
| `delete.rs` | Permanent delete and Recycle Bin delete, never following reparse points. |
| `proc.rs` | Runs external commands: `.cmd` shim resolution, timeout, no console window, priority. |
| `store.rs` | `settings.json`, `last-scan.json`, `history.jsonl` under `%APPDATA%\Sweep`. |
| `tray.rs`, `schedule.rs`, `platform/win.rs` | Tray icon/menu, autostart, daily rescan, toasts, background priority. Adapted from Recast. |
| `commands.rs` | ★ existing Explore commands + the new Clean commands. |

New dependencies (expected): `tauri` `tray-icon` feature,
`tauri-plugin-notification`, `tauri-plugin-single-instance`, `windows` (Shell,
Com, FileSystem, Registry, Threading), `dirs`, `tempfile` (dev).

### Rules table (`sources/project.rs`)

A candidate is a folder whose **name** matches (case-insensitive) and whose
**parent** contains a marker:

| Folder | Marker in parent (any of) |
|---|---|
| `node_modules` | `package.json` |
| `.next` | `next.config.js` / `.mjs` / `.ts` |
| `dist` | `package.json`, `vite.config.*`, `tsconfig.json` |
| `target` | `Cargo.toml` |
| `build`, `.gradle` | `build.gradle`, `build.gradle.kts`, `settings.gradle*` |
| `__pycache__` | any `*.py` file |
| `.venv`, `venv` | `pyproject.toml`, `requirements.txt`, `setup.py` |

Candidates nested inside another candidate are never reported separately (the
walker stops at the outer one).

**The walker never descends into** (whether or not it is a candidate):
`node_modules`, `site-packages`, `.venv`, `venv`, `vendor`, `.git`; any reparse
point; protected roots (`%WINDIR%`, `Program Files*`, `ProgramData`,
`$Recycle.Bin`, `System Volume Information`); `%APPDATA%`, `%LOCALAPPDATA%`; and
top-level tool folders under `%USERPROFILE%` (any dot-folder such as `.vscode*`,
`.cursor`, `.cargo`, `.rustup`, `.nuget`, `.gradle`, `.m2`, `.android`, plus
`scoop`). Those areas belong to `caches.rs` / `android.rs` only. This stops it
matching `node_modules` inside editor extensions, or a published package's
`dist` inside a global `npm\node_modules`.

### Global caches (`sources/caches.rs`)

| Cache | Path (Windows) | Clean |
|---|---|---|
| npm | `%LOCALAPPDATA%\npm-cache` | `npm cache clean --force` |
| pnpm | `%LOCALAPPDATA%\pnpm\store` | `pnpm store prune` (never delete the store wholesale: live projects hard-link into it) |
| yarn | `%LOCALAPPDATA%\Yarn\Cache` | `yarn cache clean` |
| Cargo | `%USERPROFILE%\.cargo\registry\{cache,src}`, `.cargo\git\checkouts` | delete those subfolders only |
| Gradle | `%USERPROFILE%\.gradle\caches` | delete folder |
| pip | `%LOCALAPPDATA%\pip\Cache` | `pip cache purge` |
| NuGet | `%USERPROFILE%\.nuget\packages` | `dotnet nuget locals global-packages --clear` |

- A path that doesn't exist is not a candidate. Paths come from env vars only
  (`npm config get cache` etc. not queried in v1).
- Where a tool command is listed, Sweep falls back to deleting the folder
  **only when the tool is not found**. If the tool runs and fails or times out,
  the row reports failure and nothing is deleted by hand.
- Tools are resolved including `.cmd` shims (`npm.cmd`, `pnpm.cmd`, `yarn.cmd`).
- Gradle and Cargo caches are skipped (reason shown) while a Gradle daemon or
  `cargo`/`rustc` process is running.

### Docker (`sources/docker.rs`)

- Acts only when `docker context inspect` shows a local endpoint (Docker Desktop
  named pipe). A remote context → grey row "Remote Docker context, skipped".
- Daemon not reachable → grey row "Docker not running".
- Rows, from `docker system df -v --format json`:

| Row | Clean | Pre-ticked |
|---|---|---|
| Dangling images | `docker image prune -f` | yes |
| Build cache | `docker builder prune -f` | yes |
| Unused tagged images (one row; dialog lists tags) | `docker rmi <ids shown>` | never — locally built images may not be re-pullable |
| Each stopped container (name, image) | `docker rm <id>` | never — its writable layer may hold data |

- Docker items run **sequentially**: containers first, then images. Images are
  always removed by the **exact ids shown in the dialog**, never by `prune -a`,
  so removing a container can't widen what gets deleted.
- "Freed" for Docker is the change in Docker's own `df` totals. A note explains
  that on Docker Desktop (WSL2) the host disk only shrinks after the VHDX is
  compacted.

### Android (`sources/android.rs`)

- Locations: AVD dir = `ANDROID_AVD_HOME`, else `%ANDROID_USER_HOME%\avd`, else
  `%USERPROFILE%\.android\avd`. SDK = `ANDROID_HOME`, else `ANDROID_SDK_ROOT`,
  else `%LOCALAPPDATA%\Android\Sdk`.
- **AVDs:** each `*.avd` folder (+ its `.ini`), one row each. An AVD with
  `*.lock` files (emulator running) is skipped with a reason. Clean via
  `avdmanager delete avd -n <name>` if found, else delete both. Never pre-ticked.
- **Unused system images:** `system-images` not referenced by any AVD's
  `config.ini` — **only if the AVD dir was found and every `config.ini` read
  successfully**; otherwise no system image is a candidate. Never pre-ticked.
- **Old build-tools:** every version but the newest, listed but never
  pre-ticked (projects pin `buildToolsVersion`).

## Safety (`safety.rs`)

A project candidate is eligible only if **all** hold:

1. Name matches a rule and the rule's marker exists in the parent.
2. Neither the candidate nor any of its ancestors is a reparse point.
3. **Git.** Find the **innermost** repo with `git -C <parent> rev-parse
   --show-toplevel` (a `.git` *file*, as in worktrees and submodules, counts as a
   repo; a submodule is judged by its own repo). Eligible only if
   `git -C <root> ls-files -z -- <path>` exits 0 with **empty** output (always
   required: this catches force-added files under an ignored folder), **and**
   `git check-ignore -q <path>` exits 0 or the folder is untracked. Any
   non-zero exit (e.g. "dubious ownership"), timeout, or git missing while a
   `.git` exists up the tree → shown but **not eligible**.
4. Not under a protected root or walker skip-area, not matched by a name
   exclusion (`exclude.rs`), and not under a **path exclusion** (prefix match in
   settings, added by the row action "Never sweep this").

Every candidate (any source) must also still exist, and for filesystem items
its canonical path must be unchanged since the scan.

**Delete invariants (`delete.rs`):**
- Permanent folder delete uses `std::fs::remove_dir_all`, which on Windows (Rust
  ≥ 1.58.1) removes junctions/symlinks inside the tree as links without
  following them and resists path-swap races. This covers pnpm and `npm link`
  junctions in `node_modules`. Read-only files are retried after clearing the
  attribute. A test proves the junction behaviour on real NTFS.
- Immediately before each delete, all safety checks are re-run.
- Recycle Bin mode: `IFileOperation` on a dedicated STA COM thread with an
  `IFileOperationProgressSink`. In `PreDeleteItem`, if
  `TSF_DELETE_RECYCLE_IF_POSSIBLE` isn't set (item too big for the bin), return
  `E_ABORT` and report the item as failed — it is **never** silently deleted
  permanently.

## Defaults and git context

- Git badge per project: `clean`, `dirty` (uncommitted changes), `no-git`, or
  `unknown` (git error/missing).
- **Last touched** = later of last commit date and the newest mtime of files
  directly in the project folder (non-recursive, excluding candidates).
- **Pre-ticked:**
  - project candidates last touched ≥ 30 days ago (setting) with badge `clean`;
  - for `no-git` projects, only `node_modules`, `target`, `.next`,
    `__pycache__`, `.gradle` (same age rule);
  - caches > 1 GB;
  - Docker dangling images and build cache.
- **Never pre-ticked:** `dirty`/`unknown` projects; `dist`/`build` in `no-git`
  projects; any `.venv`/`venv` (requirement files are often incomplete); AVDs;
  system images; build-tools; unused tagged images; stopped containers.
- Ineligible candidates are shown with their reason and cannot be ticked.

## Data flow

**Roots.** First run proposes `%USERPROFILE%` (subject to the skip-areas
above). "All drives" adds each fixed drive root. The user can add/remove roots.
Caches, Docker and Android are checked regardless of roots.

**Full scan** (on open when results are > 24 h old, or Rescan):
1. All sources' `detect` run in parallel.
2. Events stream to the UI: `candidate-found` (size pending), then
   `candidate-sized`. Sizing (`size.rs`) is a size-only rayon walk (no node per
   file) that doesn't follow reparse points, sums **allocated** size
   (`GetCompressedFileSizeW`), skips cloud placeholders
   (`RECALL_ON_DATA_ACCESS` / `OFFLINE` attributes), and counts a hard-linked
   file (link count > 1, same volume + file id) once per scan.
3. Git info is resolved once per repo root.
4. The result is written to `last-scan.json`; the app opens on it instantly next
   time with a "scanned N h ago" label.

Each scan has a `scan_id`. `scan_cancel` stops the walk cooperatively (atomic
flag checked per directory). Scans and cleans are mutually exclusive: a
background scan is postponed while a clean runs or the confirm dialog is open.

**Background** (`schedule.rs`): once per 24 h (timestamp in settings, checked at
start and hourly), run the full scan on a dedicated rayon pool whose
`start_handler` puts each worker in `THREAD_MODE_BACKGROUND_BEGIN`; child
processes are spawned with `BELOW_NORMAL_PRIORITY_CLASS`. If the **pre-ticked**
total ≥ threshold (default 20 GB), show one toast ("Sweep: 34 GB reclaimable",
click opens the app); repeat only when that total has grown by ≥ 5 GB or 7 days
have passed. Tray tooltip shows the latest total. Tray menu: Open, Rescan now,
Pause reminders (24 h / until resumed), Quit. Autostart via
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, on by default, toggleable.
Single instance.

**Idle footprint.** Closing the window **destroys** it (and its WebView2
processes) rather than hiding it; only the Rust tray process stays resident
(target: a few MB idle). Opening from the tray or a toast recreates the window,
which loads `last-scan.json` and renders instantly. A launch at Windows startup
creates no window at all. Scans and cleans run in the Rust process, so they keep
going when the window is closed; reopening subscribes to their progress events
and shows the current state.

**IPC:** `scan_start(roots?)`, `scan_cancel`, `get_results`,
`clean(scan_id, ids, mode)` (streams `clean-progress`; rejected if `scan_id` is
not the current scan; ids are paths or Docker/AVD ids within that scan),
`get_settings`, `set_settings`, `reveal(path)`. Explore keeps its commands.

## Clean flow

1. **Reclaim N GB** opens a confirm dialog: total, count, per-kind list (with
   Docker image tags), mode.
2. For each item, re-run safety (project items) or existence checks (others).
   Failing items are skipped with the reason.
3. Up to 4 filesystem items are deleted concurrently; Docker and tool-command
   items run sequentially. Per-item progress.
4. Per-item result: `freed`, `partial { freed, reason }` (e.g. file in use),
   `failed { reason }`, `skipped { reason }`. No automatic retry.
5. Re-measure what was freed; append one line per item to `history.jsonl`; show
   a summary.

`settings.dryRun = true` deletes nothing, writes what would be deleted to
`history.jsonl` with `"dryRun": true`, and the summary says "Dry run".

## UI

React 19. Two tabs.

- **Clean** (default): header with total reclaimable + selected; group toggle
  *by project / by kind*; rows with checkbox, name/path, kind, size, last
  touched, git badge, reason when not pre-ticked or not eligible; right-click
  "Reveal in Explorer" and "Never sweep this"; footer with skipped-folder count;
  **Reclaim** button. Settings: roots, name and path exclusions, age threshold,
  reminder threshold, delete mode, autostart, dry run.
- **Explore**: the existing tree, treemap, largest files and by-type views,
  ported to React with the same behaviour.

**Large lists.** The Clean table renders only the visible rows (windowed list,
e.g. `@tanstack/react-virtual`), so thousands of candidates stay smooth. Group
headers and totals are computed from data, not from rendered rows.
`candidate-sized` events are batched (applied at most every 100 ms) so a fast
scan doesn't re-render per event.

## Error handling

- Unreadable folders: skipped and counted (existing behaviour).
- External tools missing → that source or badge degrades as described; never
  blocks other sources. Detection commands time out after 60 s, clean commands
  after 15 min. All run with `CREATE_NO_WINDOW`.
- Corrupt `settings.json` / `last-scan.json` → renamed to `.bak`, defaults used.
- Partial delete failures are reported per item, never fatal to the batch.

## Testing

**Rust (temp dirs via `tempfile`):**
- Rules: marker required; `build` with no marker rejected; nested candidates
  collapsed; case-insensitive names.
- Walker: does not descend into candidates or skip-areas;
  `node_modules\pkg\dist` and `.vscode\extensions\x\node_modules` never
  candidates; reparse points skipped.
- **Junction inside a candidate:** deleting the candidate removes the junction
  and leaves the target's files intact (real NTFS junction).
- Ancestor reparse point → not eligible.
- Git: tracked `dist` rejected; ignored `dist` accepted; ignored folder with one
  force-added file rejected; nested repo inside an ignored folder judged by the
  inner repo; untracked folder accepted; git error / missing → not eligible.
- Re-check before delete catches a candidate whose marker vanished.
- Recycle Bin: too-large item aborted and reported failed (progress-sink path).
- Sizing: hard-linked file counted once; allocated size used.
- Caches: path detection with overridden env vars; tool-failed ≠ fallback.
- Docker: parse recorded `docker system df -v` JSON; tagged images/containers
  never pre-ticked; image clean uses exact ids; remote context skipped.
- Android: env-var resolution; unreadable AVD dir → no system-image candidates;
  locked AVD skipped.
- Reminder logic: threshold, +5 GB, 7-day rules; uses pre-ticked total.

**Frontend (Vitest):** default-tick rules, grouping and totals, confirm-dialog
numbers, ineligible rows untickable, totals correct with 5,000 candidates while
only visible rows are rendered.

**Manual resource check:** with the window closed, Sweep's processes total a few
MB (no `msedgewebview2.exe` children left); a scan started then window closed
still finishes and toasts.

**Manual before release:** scan `Desktop\repos` and compare candidate sizes with
a manual measurement; run once with `dryRun` on the owner's machine; then one
real clean of a throwaway project.

## Build order

Riskiest and most valuable first; each step leaves a usable app:
1. Project folders + safety + delete + Clean tab (React).
2. Global caches.
3. Tray, autostart, background rescan, toasts.
4. Docker.
5. Android.
6. Recycle Bin mode (progress sink).
7. Explore tab ported to React.

## Migration from storage-analyzer

- Keep the Rust Explore modules unchanged; add new modules alongside.
- Replace `src/` with a React app. Until step 7 the Explore tab is hidden;
  the old vanilla views stay in git history for reference during the port.
- Rename product (`tauri.conf.json` productName/identifier, window title,
  README); reuse the existing release workflow and add Recast's CI checks
  workflow.
