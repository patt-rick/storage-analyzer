# Sweep Step 3: Tray, Autostart, Daily Background Rescan, Toasts Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Sweep lives in the tray. Closing the window destroys it and the app keeps running. Sweep starts with Windows, windowless. Once a day it rescans quietly at background priority. When the pre-ticked total passes a threshold, a toast reminds the user, and clicking it opens the window. Only one Sweep runs at a time. A background rescan only ever scans and notifies. It never deletes anything.

**Architecture:** Pure rules (when to scan, when to remind, pause, tooltip text, sizes) live in a new `reminder.rs` and are unit-tested without a clock or a UI. `schedule.rs` is a thin loop thread that asks those rules what to do, and starts scans through the same `start_scan` pipeline the Clean tab uses (factored out of `scan_start`). A daily scan runs on a dedicated rayon pool whose workers are in Windows background mode. Programs those workers start (git) run below normal priority. `tray.rs`, `toast.rs` and `window.rs` are the Tauri glue. `autostart.rs` keeps one `HKCU\…\Run` value in step with the new `autostart` setting. The step-1 close guard (no exit mid-delete) moves from closing the window to quitting the app, because closing the window no longer ends the process.

**Tech Stack:** Rust 1.96, Tauri 2.12.7 (`tray-icon` feature), `tauri-plugin-notification` 2.8.1, `tauri-plugin-single-instance` 2.5.5, rayon 1.12, `windows` 0.62 (adds `Win32_System_Registry`); React 19, Vitest. CI (`.github/workflows/ci.yml`) runs `npm test`, `npm run build`, `cargo test`, `cargo clippy --all-targets -- -D warnings` and `npx tauri build --debug --no-bundle`.

**Spec:** `docs/superpowers/specs/2026-11-24-sweep-design.md`. This plan covers build step 3 of 7, using the sections "Decisions taken" (Background), Architecture (`tray.rs`, `schedule.rs`, `platform/win.rs`), Data flow ("Scans and cleans are mutually exclusive…", **Background**, **Idle footprint**), UI (Settings: reminder threshold, autostart) and Testing ("Reminder logic…", manual resource check). Docker (4), Android (5), Recycle Bin (6) and the Explore port (7) are out of scope. The Explore tab stays hidden.

**Source of truth:** the code on `feat/sweep-step2` at `2d28928` (steps 1 and 2 finished). This plan is the first commit on `feat/sweep-step3`, branched from there. Every snippet below was written against that commit. If the compiler disagrees with a snippet, follow the code and keep the behaviour and the tests.

**Reference app:** `C:\Users\Patrick Ackom\Desktop\repos\recast` (Tauri 2.12.7, same plugin versions). Sweep follows Recast's tray (`tray.rs`), single-instance-first plugin order (`lib.rs`), Run-key value name matching `productName` (`shell.rs`) and notification click handler (`toast.rs`). It deliberately differs where the owner's decisions or our scope require:
- Recast *hides* its window on close. Sweep *destroys* it.
- Recast passes `--autostart`. Sweep passes `--background`.
- Recast registers button sets. Sweep's toast has no buttons; a click just opens the window.
- Recast creates its windows in `setup`. Sweep creates its one window only when asked, from a non-main thread (Decision 15).

**Owner rules (from `~/.claude/CLAUDE.md`):** an Opus subagent reviewed this plan adversarially (2026-11-24, against `2d28928`) and its findings are folded in (see the end of this plan). Another Opus review of the finished work happens before it is reported done (Task 11, Step 13). Lint-only fixes get no review: verify with clippy and move on.

**Low memory:** the owner's machine is short on RAM. Every cargo command in this plan runs with `-j 2`, and `tauri` builds run with `CARGO_BUILD_JOBS=2` set (PowerShell: `$env:CARGO_BUILD_JOBS = "2"`).

---

## Decisions (spec gaps and ambiguities, each settled on the safe side)

1. **A background scan only scans.** The daily scan, and the tray's "Rescan now", go through `start_scan` → `sweep::run_scan`, the same pipeline as the Rescan button. That pipeline finds and sizes candidates and saves `last-scan.json`. It never calls `clean`, `delete` or a cache tool. Pre-ticks only mark rows in the saved results. Nothing is ever deleted without the user confirming the dialog in the window. A guard test (Task 8) checks that the new background modules never name a clean or delete function.
2. **The daily timestamp lives in `%APPDATA%\Sweep\schedule.json`, not `settings.json`.** The spec says "timestamp in settings", but the Settings panel saves the whole `Settings` object it loaded. A Save from a page opened before a scan would write the old timestamp back. `schedule.json` (`ScheduleState`) holds `lastScanAt`, `notifiedTotal`, `notifiedAt` and `pausedUntil`. Writes go through `AppState::update_schedule`, which holds a lock for the whole load–change–save, so the scan thread and the tray menu never lose each other's change. It is corrupt-safe like the other store files (backed up to `.bak`, defaults used), and its crashed-save temp files are cleaned at start.
3. **"Once per 24 h" counts any scan that ran to the end.** A Rescan click, a tray Rescan and a daily scan all set `lastScanAt` when they finish uncancelled. A cancelled scan doesn't count: the next check runs it again. The UI's own rule (rescan on open when results are > 24 h old) is unchanged.
4. **When the scheduler checks.** The first check runs 2 minutes after start, because a sign-in is busy and the spec's "checked at start" doesn't need the very first second. After that it checks hourly, or sooner if the scan falls due sooner. When a scan is due but must wait, the scheduler retries every 10 minutes. A last scan dated up to one day in the future (clock moved back) counts as fresh. Further in the future than that, a scan is due.
5. **A daily scan waits while the window is open, while Sweep is busy, or while it is quitting.** Busy means a scan or a clean is running. The spec says it waits "while a clean runs or the confirm dialog is open". The confirm dialog only exists inside the window, so "the window is open" covers it. It also covers more: a scan swapping the results would wipe the ticks the user is choosing and make an open confirm dialog's clean fail as "out of date". While the window is open, the page already rescans results older than 24 hours itself.
6. **The close guard moves from the window to quitting.** Step 1 refused to close the window mid-clean because closing it ended the process mid-delete. Now closing destroys only the window (owner decision). The spec says cleans keep running, so a close is never refused. The process now ends only through **Quit** in the tray, so the guard sits there:
   - Quit while idle exits at once.
   - Quit while scanning cancels the scan and exits at once. A scan is safe to interrupt, and `last-scan.json` is replaced atomically.
   - Quit while cleaning stops after the items already started, then exits. A toast says so. This is step 1's "Stop after current items and close", now meaning quit.
   - From the moment Quit is chosen, no scan or clean can start. `claim` refuses "Sweep is quitting".
   - A last guard sits in `RunEvent::ExitRequested` (`AppState::exit_allowed`, tested): any exit with a code (`app.exit`) is refused while a clean runs. Closing the last window (no code) never exits.

   Step 1's Rust tests for the guard keep every assertion. Only the names change from close to quit. The page's "close-blocked" banner and its "Stop after current items and close" button go away (the event is never sent now), and so do their two UI tests. The safety they covered (never end the process mid-delete) is now tested on the quit path (Task 6).
7. **A clean ends properly without a window.** The clean's last steps (`clean-done`, the quit check, and the tooltip refresh from Task 8) move from after the awaited reply into a drop guard (`CleanEndOnDrop`) inside the worker. They run when the window was closed mid-clean too, or after a panic. Idle is still set before they run, as step 1 requires.
8. **Pause reminders pauses toasts only.** Daily scans keep running, so the tooltip stays current. Pause choices are "for 24 hours" and "until I resume". The pause is kept in `schedule.json` and survives a restart. While paused, the two pause items are disabled and "Resume reminders" is enabled. The scheduler re-syncs these states each check, so an expired 24-hour pause shows as resumed within the hour.
9. **"Rescan now" in the tray is the user asking.**
   - If the window is open, Sweep focuses it and sends `rescan-requested`. The page starts its usual Rescan unless it is busy or a dialog is open, so the user's ticks and confirm dialog are respected.
   - If the window is closed, Sweep runs the scan at **normal** priority. Only the daily scan is "background". When the scan ends, a toast shows the result whatever the total and even while reminders are paused, because it is an answer to the user's request. If the total also meets the reminder rule, it counts as that reminder.
   - If Sweep is busy, a toast says why.
   - A Rescan the user started from the page counts the same way once the window is gone: if it ends with no window open, its result is toasted like a tray Rescan. This is the spec's manual check "a scan started then window closed still finishes and toasts". A Rescan that ends with the window open never toasts; the page shows it.
10. **The reminder.** The total is the pre-ticked total: the size of every row that is eligible and pre-ticked, from the results with the user's current exclusions applied (`AppState::results()`, the same rows the page shows). Sizes use GiB, as the page's `humanSize` does ("20.0 GB" means 20 × 2³⁰ bytes). A toast shows when all of these hold: the total ≥ the threshold (`reminderGb`, default 20, at least 1), reminders aren't paused, the window isn't open, and either no reminder was shown before, or the total has grown by ≥ 5 GiB since the last one, or 7 days have passed since it. A last reminder dated in the future (clock moved back) allows a new one. The tray tooltip shows the same total ("Sweep: 34.0 GB reclaimable"), recounted after every scan and after every clean, and kept as `lastTotal` in `schedule.json`. At start the tooltip shows `lastTotal`, so a windowless start never loads `last-scan.json` just for the tooltip (Decision 17).
11. **Autostart writes Sweep's own Run value, not a plugin.** The value is `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, name `Sweep` (= `productName`, which the Tauri NSIS uninstaller removes), data `"<exe>" --background`. It is written with the `windows` registry API (the spec's `windows` + Registry; `tauri-plugin-autostart` would add a crate and an npm package for three calls).
    - It is synced at start and on every Settings save. On by default. A Save whose registry write fails reports "Settings saved, but starting with Windows couldn't be changed: …".
    - Task Manager's "Disable" (the separate `StartupApproved` key) is left alone and so still wins.
    - **Debug builds, and any exe running from a `…\target\debug` or `…\target\release` folder, never touch the Run key** unless `SWEEP_DEV_AUTOSTART=1` is set. A sign-in never starts a build out of the repo (a local `npx tauri build` exe included), and `tauri dev`, CI and tests don't register anything. The notification plugin tells these builds apart the same way.
12. **Launch modes.** `--background` (from the Run value) creates no window. Any other start opens the window. Single instance: the single-instance plugin is registered first. A second start forwards its arguments to the first instance. The first instance opens its window, unless the second start was itself `--background` (e.g. a repeated sign-in), which does nothing.
13. **Toast click.** `tauri-plugin-notification` 2.8.1 reports a click on Windows only while the toast is on screen (its docs), so `on_action` opens the window. A click in the Action Center makes Windows start the app's exe (installed builds carry the app id). Single instance turns that start into "open the window". Debug builds run without an app id, so their toasts appear under PowerShell, and an Action Center click may do nothing. This is a known dev-only limitation.
14. **Background priority.** A daily scan runs inside `pool.install` on a pool built for that scan:
    - The pool has half the cores, at least 1 and at most 4 (the machine is low on memory).
    - Each worker calls `SetThreadPriority(THREAD_MODE_BACKGROUND_BEGIN)` in its `start_handler` (low CPU, I/O and memory priority) and marks itself with a thread-local flag.
    - `proc::command` adds `BELOW_NORMAL_PRIORITY_CLASS` to the creation flags of any program started from a marked thread. During a scan that means git.
    - Every rayon call inside `run_scan` (the project walk, the per-source detect, sizing) runs on that pool.
    - If the pool can't be built, the scan runs at normal priority, since the priority is only a hint.
    - User and tray scans are unchanged.
15. **One window, built from a non-main thread.** `tauri.conf.json`'s window becomes `"label": "main", "create": false`, so Tauri builds no window at start. Tauri warns that building a window on Windows deadlocks inside synchronous commands and event handlers, so `window::open` builds it on a new thread. An `AtomicBool` keeps two opens racing from building two windows. Opening an existing window unminimizes, shows and focuses it. Closing destroys it, and with it its WebView2 processes. The page reloads `last-scan.json` through `get_results` and renders at once, and reattaches to a running scan or clean as in step 1.
16. **No new npm package and no capability change.** Toasts, the tray and single-instance run in Rust only. `tauri` stays 2.12.7, matching `@tauri-apps/api` 2.12.5 and `@tauri-apps/cli` 2.12.6. The two plugins are Rust-only, so `tauri build`'s crate/npm drift check has no new pair to compare. Both versions are the ones Recast builds with, and they are already in the local cargo registry.
17. **Idle footprint.** The spec's target is a few MB with the window closed. A windowless start loads no results: the tooltip comes from `lastTotal` (Decision 10). After the window has been open, or after a scan, the process also holds the latest results in memory, because they are needed to clean without a rescan and to render at once. Dropping them once the window closes is a possible follow-up, not part of this step. Task 11 measures the footprint in both cases and reports the figures against the spec's target.
18. **Known limitation:** a Windows sign-out or shutdown during a clean can't be refused. The clean stops where Windows ends the process. Each delete is whole or reported per item, and history is written per item (step 1). The next scan shows what is left.

---

## How a background scan relates to user-started scans and cleans

| Situation | What happens |
|---|---|
| Daily scan due, window open | Waits (Decision 5); retried every 10 min. The page itself rescans results > 24 h old on open. |
| Daily scan due, a user scan or a clean running (window closed mid-clean) | Waits; retried every 10 min. |
| Daily scan running, user opens the window | The page attaches to it (step 1's `scan_status` reattach). The list fills in as the scan goes. "Cancel scan" cancels it, and a cancelled daily scan is retried at the next check. |
| Daily scan running, user clicks Rescan or Reclaim | Can't happen from a page that attached: Rescan becomes "Cancel scan" and Reclaim is disabled while scanning. A refused `scan_start` / `clean` says "Sweep is busy". |
| Daily scan finishes | Saves `last-scan.json` and `lastScanAt`, refreshes the tooltip, and may toast (Decision 10). It never cleans. |
| User clicks Rescan while idle | Unchanged from step 1. When it finishes it also sets `lastScanAt` and refreshes the tooltip. If the window was closed meanwhile it toasts its result (Decision 9); otherwise it never toasts. |
| Clean running, user closes the window | The clean goes on (Decision 7). Reopening shows `Cleaning n/m…` (step 1 reattach). |
| Quit while scanning / cleaning | Decision 6. |
| Confirm dialog open | The window is open, so no daily scan. A tray "Rescan now" is ignored by the page while the dialog is open. |

Scans and cleans stay mutually exclusive through step 1's single `busy` claim. Every origin (`ScanOrigin::User`, `Tray`, `Daily`) claims the same way.

---

## File map

Rust (`src-tauri/src/`):

| File | Status | Responsibility |
|---|---|---|
| `reminder.rs` | create | Pure rules: `ScheduleState`, `next_step`, `remind`, `pre_ticked_total`, `threshold_bytes`, `human_size`, `tooltip`, `toast_title`, timing constants |
| `background.rs` | create | `pool()`: the rayon pool a daily scan runs on (background-mode workers, marked for below-normal child processes) |
| `autostart.rs` | create | Run-value rules (`run_command`, `launched_in_background`, `change`, `may_touch_registry`) and `apply(want)` |
| `window.rs` | create | `MAIN`, `is_open`, `open` (build on a separate thread, never twice) |
| `toast.rs` | create | `init` (click → open window), `show` |
| `tray.rs` | create | Tray icon, menu (Open, Rescan now, Pause ×2, Resume, Quit), `show_pause`, `show_total`, `refresh_total` |
| `schedule.rs` | create | Scheduler thread, `scan_ended` (tooltip + reminder), `rescan_now`; guard test that no background module names a clean/delete |
| `store.rs` | modify | `Settings.autostart`, `Settings.reminder_gb`; `load_schedule`/`save_schedule`; `schedule.json` temp files count as ours |
| `proc.rs` | modify | Thread-local background mark; `creation_flags` adds `BELOW_NORMAL_PRIORITY_CLASS` on marked threads |
| `platform/win.rs` | modify | `BELOW_NORMAL_PRIORITY_CLASS`, `enter_background_mode`, `user_reg_get`/`user_reg_set`/`user_reg_delete` |
| `clean_cmds.rs` | modify | Quit semantics (`blocks_exit`, `request_quit`, `quitting`), `is_idle`, `schedule_state`/`update_schedule`, `pre_ticked_total`, `ScanOrigin`/`ScanEnd`/`start_scan`/`run_on`, `CleanEndOnDrop`, `clean_cancel()` without `close`, `set_settings` applies autostart |
| `lib.rs` | modify | New modules; single-instance first; notification plugin; setup (tray, toasts, startup sync, scheduler, window unless `--background`); no close guard on the window; `ExitRequested` guard |
| `Cargo.toml`, `Cargo.lock` | modify | `tray-icon` feature, the two plugins, `Win32_System_Registry` |
| `tauri.conf.json` | modify | Window `"label": "main"`, `"create": false` |

Frontend (`src/`):
- `api.ts`: `Settings.autostart` and `reminderGb`, `cleanCancel()` without arguments, `onRescanRequested`, `onCloseBlocked` removed.
- `clean/CleanView.tsx`: close offer removed, tray "Rescan now" handled.
- `clean/SettingsPanel.tsx`: autostart checkbox, reminder threshold.
- `components/Titlebar.tsx`: the Close button's tooltip.
- Tests beside them.
- `useScan.ts` needs no change: the reattach already covers a scan started while the page was away.

Docs: `README.md`.

**Conventions for every task:**
- Run Rust commands from `src-tauri/` and frontend commands from the repo root.
- Use `cargo test -j 2` and `cargo clippy -j 2 --all-targets -- -D warnings`. Both must pass before every Rust commit (CI's rules).
- Temp folders that any safety check judges come from `testutil::tmp()`, never `tempfile::tempdir()`. A plain `tempfile::tempdir()` is fine for store files.
- Items added before Task 8 wires them in are used only by tests, so the non-test build reports them as dead code. Put `#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task N` on exactly the items the compiler names. Task 8 removes every such line (`grep -rn "step 3: used from" src` prints nothing), and clippy must still pass. Never silence any other lint.
- Tests never write the real `Run` key: registry tests use a throwaway `HKCU\Software\SweepTest-<pid>-<n>` key and delete it.

**Safety conventions (unchanged from steps 1–2, plus this step's):**
- No new code path deletes anything. Background modules only scan, save results, write `schedule.json`, show toasts and set the tooltip (Decision 1, guard test in Task 8).
- Every step-1/step-2 safety test stays, with every assertion. The only edits to existing tests: the four close-guard tests are renamed from close to quit with identical assertions (Task 6), the store test that builds a full `Settings` gains the two new fields (Task 2), and the two UI tests of the removed close banner are removed (Decision 6), and two UI tests that checked `cleanCancel(false)` now check `cleanCancel()` (Task 9; the argument is gone). Nothing else in an existing test changes.
- The process never exits mid-clean through Sweep's own code (Decision 6).

---

### Task 0: Branch

The branch already exists (created from `feat/sweep-step2` at `2d28928`; this plan is its first commit).

- [ ] **Step 1: Check the branch**

```bash
cd "C:/Users/Patrick Ackom/Desktop/repos/sweep"
git rev-parse --abbrev-ref HEAD
git merge-base --is-ancestor 2d28928 HEAD && echo "has step 2"
git status --short
```

Expected: `feat/sweep-step3`, then `has step 2`, then no output (clean tree). If the branch is missing or another branch is checked out, stop and ask. Don't create or switch branches.

---

### Task 1: Dependencies

**Files:** Modify `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`.

- [ ] **Step 1: Edit `Cargo.toml`**

Replace the `tauri` line and add the two plugins after `tauri-plugin-dialog`:

```toml
tauri = { version = "2", features = ["tray-icon"] }
tauri-plugin-opener = "2"
tauri-plugin-dialog = "2"
tauri-plugin-notification = "2.8.1"
tauri-plugin-single-instance = "2.5.5"
```

Add `"Win32_System_Registry"` to the `windows` features (keep the others):

```toml
windows = { version = "0.62", features = ["Win32_Foundation", "Win32_Storage_FileSystem", "Win32_Security", "Win32_System_JobObjects", "Win32_System_Registry", "Win32_System_SystemInformation", "Win32_System_Threading"] }
```

- [ ] **Step 2: Build**

Run (from `src-tauri/`): `cargo build -j 2`
Expected: builds. Then:

```bash
grep -A1 -E '^name = "(tauri|tauri-plugin-notification|tauri-plugin-single-instance)"$' Cargo.lock
```

Expected: `tauri` `2.12.7`, `tauri-plugin-notification` `2.8.1`, `tauri-plugin-single-instance` `2.5.5`. If cargo picked a newer `tauri` (2.13+), stop: the npm `@tauri-apps/api`/`cli` are 2.12 and `tauri build` would refuse the drift. Pin `tauri = "=2.12.7"` and rebuild.

- [ ] **Step 3: Commit**

```bash
git add src-tauri/Cargo.toml src-tauri/Cargo.lock
git commit -m "build: add tray-icon, notification and single-instance for step 3"
```

---

### Task 2: Settings: autostart and reminder threshold

**Files:** Modify `src-tauri/src/store.rs`, `src/api.ts`, `src/clean/CleanView.test.tsx`, `src/clean/SettingsPanel.test.tsx`.

- [ ] **Step 1: Write the failing tests** (in `store.rs`'s `tests` module)

```rust
    #[test]
    fn autostart_is_on_and_reminders_start_at_20_gb_by_default() {
        let s = Settings::default();
        assert!(s.autostart);
        assert_eq!(s.reminder_gb, 20);
    }

    #[test]
    fn settings_saved_before_step_3_load_with_the_new_defaults() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        fs::write(t.path().join("settings.json"), r#"{"roots":[],"ageDays":7}"#).unwrap();
        let v = s.load_settings().unwrap();
        assert_eq!(v.age_days, 7);
        assert!(v.autostart);
        assert_eq!(v.reminder_gb, 20);
    }

    #[test]
    fn a_zero_reminder_threshold_is_raised_to_1_gb() {
        let v = Settings { reminder_gb: 0, ..Settings::default() }.cleaned().unwrap();
        assert_eq!(v.reminder_gb, 1);
    }

    #[test]
    fn new_fields_use_camel_case_on_disk() {
        let json = serde_json::to_string(&Settings::default()).unwrap();
        assert!(json.contains(r#""autostart":true"#), "{json}");
        assert!(json.contains(r#""reminderGb":20"#), "{json}");
    }
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -j 2 store::tests`
Expected: FAIL to compile: `no field autostart` / `reminder_gb`.

- [ ] **Step 3: Implement**

In `Settings`:

```rust
pub struct Settings {
    pub roots: Vec<String>,
    pub name_exclusions: Vec<String>,
    pub path_exclusions: Vec<String>,
    pub age_days: u32,
    pub dry_run: bool,
    /// Start Sweep in the tray (no window) when the user signs in to Windows.
    pub autostart: bool,
    /// Remind (toast) once the pre-ticked total reaches this many GB (GiB,
    /// as the UI shows sizes). At least 1.
    pub reminder_gb: u32,
}
```

In `Default`: add `autostart: true,` and `reminder_gb: 20,`.

In `cleaned()`, replace the final `Ok(Settings { … })` with:

```rust
        Ok(Settings {
            roots,
            name_exclusions: tidy(self.name_exclusions),
            path_exclusions,
            reminder_gb: self.reminder_gb.max(1),
            ..self
        })
```

In the existing test `cleaned_settings_trim_and_drop_blanks`, add the two fields to the literal and one assertion (the rest of the test stays as it is):

```rust
            age_days: 7,
            dry_run: true,
            autostart: false,
            reminder_gb: 5,
        }
        .cleaned()
        .unwrap();
        // … existing assertions unchanged …
        assert_eq!((v.autostart, v.reminder_gb), (false, 5));
```

- [ ] **Step 4: Frontend type and fixtures**

`src/api.ts`, in `Settings`:

```ts
export interface Settings {
  roots: string[];
  nameExclusions: string[];
  pathExclusions: string[];
  ageDays: number;
  dryRun: boolean;
  /** Start Sweep in the tray when the user signs in to Windows. */
  autostart: boolean;
  /** Remind once the pre-ticked total reaches this many GB. */
  reminderGb: number;
}
```

`src/clean/CleanView.test.tsx`, in `settings()`: add `autostart: true,` and `reminderGb: 20,` after `dryRun: false,`.
`src/clean/SettingsPanel.test.tsx`: add the same two fields to each of the three settings objects.

- [ ] **Step 5: Run everything**

Run: `cargo test -j 2`, `cargo clippy -j 2 --all-targets -- -D warnings`, then from the repo root `npm test` and `npm run build`.
Expected: all pass.

- [ ] **Step 6: Commit**

```bash
git add src-tauri/src/store.rs src/api.ts src/clean/CleanView.test.tsx src/clean/SettingsPanel.test.tsx
git commit -m "feat(settings): autostart and reminder threshold"
```

---

### Task 3: Reminder and schedule rules; `schedule.json`

**Files:** Create `src-tauri/src/reminder.rs`. Modify `src-tauri/src/store.rs`, `src-tauri/src/lib.rs`.

- [ ] **Step 1: Write `reminder.rs` with its tests first (the functions as `todo!()`), and declare it**

In `lib.rs`, add `mod reminder;` after `mod queries;`. Create `src-tauri/src/reminder.rs`:

```rust
//! When to rescan in the background, when to remind, and what the tray
//! says: pure rules, tested without a clock, a tray or a toast. Nothing
//! here can clean or delete; `schedule.rs` applies these rules.

use serde::{Deserialize, Serialize};

use crate::model::Candidate;

pub const HOUR: i64 = 3_600;
pub const DAY: i64 = 24 * HOUR;
pub const WEEK: i64 = 7 * DAY;
/// Sizes in reminders are GiB, as the UI's `humanSize` shows them.
pub const GIB: u64 = 1 << 30;
/// A reminder repeats once the total has grown by this much (spec: 5 GB).
pub const GROWTH: u64 = 5 * GIB;
/// The first check after start: a sign-in is busy (Decision 4).
pub const FIRST_CHECK_SECS: i64 = 2 * 60;
/// How often the scheduler checks when nothing is due sooner.
pub const CHECK_SECS: i64 = HOUR;
/// How soon a due scan that had to wait is tried again.
pub const RETRY_SECS: i64 = 10 * 60;
/// `paused_until` for "until I resume".
pub const UNTIL_RESUMED: i64 = i64::MAX;

/// `%APPDATA%\Sweep\schedule.json`. Kept apart from `settings.json`, which
/// the Settings panel saves whole (Decision 2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScheduleState {
    /// When the last scan that ran to the end finished, whoever started it.
    pub last_scan_at: Option<i64>,
    /// The total the last reminder showed, and when it showed.
    pub notified_total: Option<u64>,
    pub notified_at: Option<i64>,
    /// No reminders until then (`UNTIL_RESUMED`: until the user resumes).
    pub paused_until: Option<i64>,
    /// The pre-ticked total last counted (after a scan or clean): the
    /// tooltip at start, without loading the results (Decision 17).
    pub last_total: Option<u64>,
}

impl ScheduleState {
    pub fn paused(&self, now: i64) -> bool {
        todo!()
    }
}

/// What the scheduler does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Scan,
    /// Check again after this many seconds.
    Wait(i64),
}

/// Is a daily scan due, and may it run now? `window_open`: the user is
/// looking at the results (Decision 5). `busy`: a scan or clean is running,
/// or Sweep is quitting.
pub fn next_step(now: i64, last_scan_at: Option<i64>, window_open: bool, busy: bool) -> Step {
    todo!()
}

/// What reminders and the tray count: eligible, pre-ticked rows.
pub fn pre_ticked_total(cands: &[Candidate]) -> u64 {
    todo!()
}

/// The reminder threshold in bytes (at least 1 GiB).
pub fn threshold_bytes(gb: u32) -> u64 {
    todo!()
}

/// Should `total` raise a reminder now? `Some(state to save)` if so (the
/// reminder is recorded only when shown), `None` if not.
pub fn remind(s: &ScheduleState, total: u64, threshold: u64, now: i64) -> Option<ScheduleState> {
    todo!()
}

/// Same text as the UI's `humanSize`: "1.5 KB", "34.0 GB", "150 GB".
pub fn human_size(bytes: u64) -> String {
    todo!()
}

/// The tray tooltip: the latest total, or just the name with no results.
pub fn tooltip(total: Option<u64>) -> String {
    todo!()
}

pub fn toast_title(total: u64) -> String {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::GitBadge;
    use crate::model::CandidateKind;

    const NOW: i64 = 1_800_000_000;

    fn row(size: Option<u64>, eligible: bool, pre_ticked: bool) -> Candidate {
        Candidate {
            id: format!("{size:?}-{eligible}-{pre_ticked}"),
            kind: CandidateKind::ProjectFolder,
            path: r"C:\p\node_modules".into(),
            folder: "node_modules".into(),
            project: r"C:\p".into(),
            size,
            badge: GitBadge::Clean,
            last_touched: None,
            eligible,
            reason: None,
            note: None,
            pre_ticked,
            tick_reason: None,
            canonical: String::new(),
        }
    }

    #[test]
    fn the_total_counts_eligible_pre_ticked_sized_rows_only() {
        let rows = [
            row(Some(10), true, true),
            row(Some(20), true, false),
            row(Some(40), false, true),
            row(None, true, true),
        ];
        assert_eq!(pre_ticked_total(&rows), 10);
        assert_eq!(pre_ticked_total(&[]), 0);
        assert_eq!(pre_ticked_total(&[row(Some(u64::MAX), true, true), row(Some(5), true, true)]), u64::MAX);
    }

    #[test]
    fn a_scan_is_due_after_a_day_or_when_never_run() {
        assert_eq!(next_step(NOW, None, false, false), Step::Scan);
        assert_eq!(next_step(NOW, Some(NOW - DAY), false, false), Step::Scan);
        assert_eq!(next_step(NOW, Some(NOW - 2 * DAY), false, false), Step::Scan);
        assert_eq!(next_step(NOW, Some(NOW - HOUR), false, false), Step::Wait(CHECK_SECS));
        // Due sooner than an hour: wake when it is due.
        assert_eq!(next_step(NOW, Some(NOW - DAY + 1800), false, false), Step::Wait(1800));
    }

    #[test]
    fn a_due_scan_waits_while_the_window_is_open_or_sweep_is_busy() {
        assert_eq!(next_step(NOW, None, true, false), Step::Wait(RETRY_SECS));
        assert_eq!(next_step(NOW, None, false, true), Step::Wait(RETRY_SECS));
        assert_eq!(next_step(NOW, Some(NOW - 3 * DAY), true, true), Step::Wait(RETRY_SECS));
        // Not due: the window doesn't matter.
        assert_eq!(next_step(NOW, Some(NOW - HOUR), true, true), Step::Wait(CHECK_SECS));
    }

    #[test]
    fn a_last_scan_in_the_future_counts_as_fresh_for_a_day_only() {
        assert_eq!(next_step(NOW, Some(NOW + 600), false, false), Step::Wait(CHECK_SECS));
        assert_eq!(next_step(NOW, Some(NOW + 2 * DAY), false, false), Step::Scan);
    }

    fn notified(total: u64, at: i64) -> ScheduleState {
        ScheduleState { notified_total: Some(total), notified_at: Some(at), ..ScheduleState::default() }
    }

    #[test]
    fn the_first_reminder_needs_the_threshold() {
        let t = threshold_bytes(20);
        let s = ScheduleState::default();
        assert_eq!(remind(&s, t - 1, t, NOW), None);
        let next = remind(&s, t, t, NOW).expect("at the threshold");
        assert_eq!((next.notified_total, next.notified_at), (Some(t), Some(NOW)));
    }

    #[test]
    fn a_reminder_repeats_after_5_gb_more_or_7_days() {
        let t = threshold_bytes(20);
        let s = notified(30 * GIB, NOW);
        assert_eq!(remind(&s, 30 * GIB, t, NOW + DAY), None, "same total next day");
        assert_eq!(remind(&s, 35 * GIB - 1, t, NOW + DAY), None, "grown by less than 5 GB");
        assert!(remind(&s, 35 * GIB, t, NOW + DAY).is_some(), "grown by 5 GB");
        assert_eq!(remind(&s, 30 * GIB, t, NOW + WEEK - 1), None);
        assert!(remind(&s, 30 * GIB, t, NOW + WEEK).is_some(), "a week later");
        // Below the threshold, no reminder whatever the record says.
        assert_eq!(remind(&s, t - 1, t, NOW + 2 * WEEK), None);
    }

    #[test]
    fn a_reminder_recorded_in_the_future_does_not_block_new_ones() {
        let t = threshold_bytes(20);
        assert!(remind(&notified(30 * GIB, NOW + DAY), 30 * GIB, t, NOW).is_some());
    }

    #[test]
    fn paused_reminders_stay_quiet_until_the_pause_ends() {
        let t = threshold_bytes(1);
        let day = ScheduleState { paused_until: Some(NOW + DAY), ..ScheduleState::default() };
        assert_eq!(remind(&day, 50 * GIB, t, NOW), None);
        assert!(remind(&day, 50 * GIB, t, NOW + DAY).is_some(), "the pause has ended");
        let forever = ScheduleState { paused_until: Some(UNTIL_RESUMED), ..ScheduleState::default() };
        assert_eq!(remind(&forever, 50 * GIB, t, NOW + 10 * 365 * DAY), None);
        assert!(forever.paused(NOW) && !ScheduleState::default().paused(NOW));
    }

    #[test]
    fn a_shown_reminder_keeps_the_rest_of_the_state() {
        let s = ScheduleState { last_scan_at: Some(7), paused_until: Some(NOW - 1), ..ScheduleState::default() };
        let next = remind(&s, 25 * GIB, threshold_bytes(20), NOW).unwrap();
        assert_eq!((next.last_scan_at, next.paused_until), (Some(7), Some(NOW - 1)));
    }

    #[test]
    fn threshold_is_in_gib_and_at_least_one() {
        assert_eq!(threshold_bytes(0), GIB);
        assert_eq!(threshold_bytes(20), 20 * GIB);
    }

    #[test]
    fn sizes_read_like_the_ui() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(34 * GIB), "34.0 GB");
        assert_eq!(human_size(150 * GIB), "150 GB");
        assert_eq!(human_size(3 * 1024 * GIB), "3.0 TB");
    }

    #[test]
    fn tooltip_and_toast_texts() {
        assert_eq!(tooltip(None), "Sweep");
        assert_eq!(tooltip(Some(34 * GIB)), "Sweep: 34.0 GB reclaimable");
        assert_eq!(toast_title(34 * GIB), "Sweep: 34.0 GB reclaimable");
    }

    #[test]
    fn schedule_state_is_camel_case_and_tolerates_missing_fields() {
        let s = ScheduleState { last_scan_at: Some(1), ..ScheduleState::default() };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""lastScanAt":1"#), "{json}");
        let back: ScheduleState = serde_json::from_str("{}").unwrap();
        assert_eq!(back, ScheduleState::default());
    }
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -j 2 reminder::`
Expected: FAIL, panics `not yet implemented`.

- [ ] **Step 3: Implement the functions**

```rust
impl ScheduleState {
    pub fn paused(&self, now: i64) -> bool {
        self.paused_until.is_some_and(|until| now < until)
    }
}

pub fn next_step(now: i64, last_scan_at: Option<i64>, window_open: bool, busy: bool) -> Step {
    if let Some(at) = last_scan_at {
        let age = now - at;
        // Up to a day in the future (clock moved back) counts as fresh.
        if age > -DAY && age < DAY {
            return Step::Wait((DAY - age).min(CHECK_SECS));
        }
    }
    if window_open || busy {
        Step::Wait(RETRY_SECS)
    } else {
        Step::Scan
    }
}

pub fn pre_ticked_total(cands: &[Candidate]) -> u64 {
    cands
        .iter()
        .filter(|c| c.eligible && c.pre_ticked)
        .filter_map(|c| c.size)
        .fold(0u64, u64::saturating_add)
}

pub fn threshold_bytes(gb: u32) -> u64 {
    u64::from(gb.max(1)) * GIB
}

pub fn remind(s: &ScheduleState, total: u64, threshold: u64, now: i64) -> Option<ScheduleState> {
    if total < threshold || s.paused(now) {
        return None;
    }
    let again = match (s.notified_total, s.notified_at) {
        (Some(last), Some(at)) => total >= last.saturating_add(GROWTH) || now - at >= WEEK || now < at,
        _ => true,
    };
    again.then(|| ScheduleState { notified_total: Some(total), notified_at: Some(now), ..s.clone() })
}

pub fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    let mut v = bytes as f64 / 1024.0;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if v >= 100.0 {
        format!("{v:.0} {}", UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

pub fn tooltip(total: Option<u64>) -> String {
    match total {
        Some(t) => toast_title(t),
        None => "Sweep".into(),
    }
}

pub fn toast_title(total: u64) -> String {
    format!("Sweep: {} reclaimable", human_size(total))
}
```

- [ ] **Step 4: `schedule.json` in the store: failing tests**

In `store.rs`'s `tests`:

```rust
    #[test]
    fn schedule_round_trips_and_defaults_when_missing() {
        use crate::reminder::ScheduleState;
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().join("Sweep"));
        assert_eq!(s.load_schedule().unwrap(), ScheduleState::default());
        let v = ScheduleState { last_scan_at: Some(5), paused_until: Some(9), ..ScheduleState::default() };
        s.save_schedule(&v).unwrap();
        assert_eq!(s.load_schedule().unwrap(), v);
    }

    #[test]
    fn corrupt_schedule_is_backed_up_and_defaults_used() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path().to_path_buf());
        fs::write(t.path().join("schedule.json"), "{oops").unwrap();
        assert_eq!(s.load_schedule().unwrap(), crate::reminder::ScheduleState::default());
        assert!(t.path().join("schedule.json.bak").exists());
    }

    #[test]
    fn schedule_temp_files_count_as_ours() {
        assert!(is_our_temp_name("schedule.json.12.3.tmp"));
        assert!(!is_our_temp_name("schedule.json.x.3.tmp"));
    }
```

Run: `cargo test -j 2 store::tests::schedule`. Expected: FAIL to compile (`load_schedule` missing).

- [ ] **Step 5: Implement**

In `impl Store` (after `save_last_scan`):

```rust
    /// The daily-scan and reminder record (`schedule.json`). Missing or
    /// corrupt (backed up) -> defaults; unreadable -> `Err`.
    pub fn load_schedule(&self) -> io::Result<crate::reminder::ScheduleState> {
        Ok(load_json(&self.file("schedule.json"))?.unwrap_or_default())
    }

    pub fn save_schedule(&self, s: &crate::reminder::ScheduleState) -> io::Result<()> {
        save_json(&self.file("schedule.json"), s)
    }
```

In `is_our_temp_name`, extend the list and its doc comment:

```rust
/// `<settings.json|last-scan.json|schedule.json>.<digits>.<digits>.tmp`,
/// exactly what `save_json` writes for the store's own files.
fn is_our_temp_name(name: &str) -> bool {
    let Some(rest) = name.strip_suffix(".tmp") else { return false };
    ["settings.json.", "last-scan.json.", "schedule.json."].iter().any(|base| {
```

(the rest of the function is unchanged).

- [ ] **Step 6: Run everything, mark dead code, commit**

Run: `cargo test -j 2`, then `cargo clippy -j 2 --all-targets -- -D warnings`.
Expected: tests pass. Clippy names the `reminder` items and the two store methods as unused. Add `#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 6` (for `ScheduleState`, `load_schedule`, `save_schedule`, `pre_ticked_total`) or `// step 3: used from Task 8` (the rest) on exactly those items. Re-run clippy until clean.

```bash
git add src-tauri/src/reminder.rs src-tauri/src/store.rs src-tauri/src/lib.rs
git commit -m "feat(schedule): reminder and daily-scan rules; schedule.json"
```

---

### Task 4: Background priority

**Files:** Create `src-tauri/src/background.rs`. Modify `src-tauri/src/platform/win.rs`, `src-tauri/src/proc.rs`, `src-tauri/src/lib.rs`.

- [ ] **Step 1: Failing tests for the platform primitive** (in `platform/win.rs`'s `tests`)

```rust
    #[test]
    fn a_thread_enters_background_mode_once() {
        std::thread::spawn(|| {
            assert!(enter_background_mode(), "first call");
            // Windows refuses a second BEGIN on a thread already in background
            // mode: proof the first one took.
            assert!(!enter_background_mode(), "already in background mode");
        })
        .join()
        .unwrap();
    }
```

- [ ] **Step 2: Implement** (in `platform/win.rs`, after `CREATE_NO_WINDOW`)

```rust
/// `BELOW_NORMAL_PRIORITY_CLASS` process creation flag.
pub const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;

/// Put the calling thread in background mode (low CPU, I/O and memory
/// priority) for the rest of its life. `false` if Windows refused (e.g. it
/// already is).
pub fn enter_background_mode() -> bool {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }.is_ok()
}
```

Run: `cargo test -j 2 a_thread_enters_background_mode_once`. Expected: PASS.

- [ ] **Step 3: Failing tests for the child-process priority** (in `proc.rs`'s `tests` module)

```rust
    #[cfg(windows)]
    #[test]
    fn creation_flags_add_below_normal_only_on_background_threads() {
        use crate::platform::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};
        assert_eq!(creation_flags(false), CREATE_NO_WINDOW);
        assert_eq!(creation_flags(true), CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }

    #[test]
    fn the_background_mark_is_per_thread() {
        let marked = std::thread::spawn(|| {
            mark_background_thread();
            on_background_thread()
        })
        .join()
        .unwrap();
        assert!(marked);
        let other = std::thread::spawn(on_background_thread).join().unwrap();
        assert!(!other, "a fresh thread is not marked");
    }

    #[cfg(windows)]
    #[test]
    fn a_program_started_from_a_background_thread_runs_below_normal() {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Threading::GetPriorityClass;
        let class = |background: bool| {
            std::thread::spawn(move || {
                if background {
                    mark_background_thread();
                }
                let mut child = command(OsStr::new("cmd"), ["/c", "ping -n 3 127.0.0.1 >nul"], None, &[], &[])
                    .spawn()
                    .expect("cmd starts");
                let class = unsafe { GetPriorityClass(HANDLE(child.as_raw_handle())) };
                let _ = child.kill();
                let _ = child.wait();
                class
            })
            .join()
            .unwrap()
        };
        assert_eq!(class(true), crate::platform::BELOW_NORMAL_PRIORITY_CLASS);
        // Unmarked: the child gets this process's class, whatever `cargo test` runs at.
        let ours = unsafe { GetPriorityClass(windows::Win32::System::Threading::GetCurrentProcess()) };
        assert_eq!(class(false), ours);
    }
```

Run: `cargo test -j 2 proc::tests`. Expected: FAIL to compile (`creation_flags`, `mark_background_thread` missing).

- [ ] **Step 4: Implement** (in `proc.rs`, above `fn command`)

```rust
thread_local! {
    /// Set on a daily scan's worker threads (`background::pool`): programs
    /// they start (git) run below normal priority.
    static BACKGROUND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Programs this thread starts from now on run below normal priority.
pub fn mark_background_thread() {
    BACKGROUND.with(|b| b.set(true));
}

pub fn on_background_thread() -> bool {
    BACKGROUND.with(|b| b.get())
}

/// No console window, ever; below normal priority from a background thread.
#[cfg(windows)]
fn creation_flags(background: bool) -> u32 {
    let below = if background { crate::platform::BELOW_NORMAL_PRIORITY_CLASS } else { 0 };
    crate::platform::CREATE_NO_WINDOW | below
}
```

In `command`, replace the `#[cfg(windows)]` block:

```rust
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(creation_flags(on_background_thread()));
    }
```

Run: `cargo test -j 2 proc::tests`. Expected: PASS.

- [ ] **Step 5: Failing tests for the pool** (create `src-tauri/src/background.rs`; add `mod background;` to `lib.rs` after `mod categories;`)

```rust
//! The thread pool a daily scan runs on (Decision 14): every worker in
//! Windows background mode, and every program a worker starts (git) below
//! normal priority. A pool is built per scan and dropped after it.

use rayon::{ThreadPool, ThreadPoolBuilder};

/// Half the cores, at least 1, at most 4: a background scan shares the
/// machine (and its memory) with whatever the user is doing.
fn workers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 4))
}

pub fn pool() -> Result<ThreadPool, String> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayon::prelude::*;

    #[test]
    fn every_worker_is_marked_and_in_background_mode() {
        let pool = pool().unwrap();
        // Nested parallel work (the walk, sizing) stays on the pool.
        assert!(pool.install(|| (0..256).into_par_iter().all(|_| crate::proc::on_background_thread())));
        let modes = pool.broadcast(|_| !crate::platform::enter_background_mode());
        assert!(modes.iter().all(|already| *already), "every worker is already in background mode");
    }

    #[test]
    fn worker_count_stays_small() {
        assert!((1..=4).contains(&workers()));
    }
}
```

Run: `cargo test -j 2 background::`. Expected: FAIL (`not yet implemented`).

- [ ] **Step 6: Implement `pool`**

```rust
pub fn pool() -> Result<ThreadPool, String> {
    ThreadPoolBuilder::new()
        .num_threads(workers())
        .thread_name(|i| format!("sweep-bg-{i}"))
        .start_handler(|_| {
            crate::platform::enter_background_mode();
            crate::proc::mark_background_thread();
        })
        .build()
        .map_err(|e| e.to_string())
}
```

- [ ] **Step 7: Run everything, mark dead code, commit**

Run: `cargo test -j 2`, `cargo clippy -j 2 --all-targets -- -D warnings`. Mark `pool` (and anything else clippy names) `// step 3: used from Task 6`.

```bash
git add src-tauri/src/background.rs src-tauri/src/platform/win.rs src-tauri/src/proc.rs src-tauri/src/lib.rs
git commit -m "feat(scan): background-priority pool for daily scans"
```

---

### Task 5: Autostart (Run value)

**Files:** Create `src-tauri/src/autostart.rs`. Modify `src-tauri/src/platform/win.rs`, `src-tauri/src/clean_cmds.rs` (`set_settings`), `src-tauri/src/lib.rs`.

**Files (addition):** `src-tauri/src/testutil.rs` (test-only registry key helper).

- [ ] **Step 1: Failing test for the registry helpers**

In `src-tauri/src/testutil.rs` (already `#[cfg(test)]`), add:

```rust
/// A throwaway `HKCU\Software\SweepTest-<pid>-<n>` key, deleted (with its
/// values) on drop. Tests never write the real Run key.
pub struct TestKey(pub String);

impl TestKey {
    pub fn new() -> Self {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        TestKey(format!(r"Software\SweepTest-{}-{n}", std::process::id()))
    }
}

impl Drop for TestKey {
    fn drop(&mut self) {
        use windows::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
        let k: Vec<u16> = self.0.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, windows::core::PCWSTR(k.as_ptr()));
        }
    }
}
```

In `platform/win.rs`'s `tests`:

```rust
    #[test]
    fn user_registry_strings_round_trip() {
        let key = crate::testutil::TestKey::new();
        assert_eq!(user_reg_get(&key.0, "v").unwrap(), None, "no key yet");
        let data = r#""C:\Program Files\Sweep\Sweep.exe" --background"#;
        user_reg_set(&key.0, "v", data).unwrap();
        assert_eq!(user_reg_get(&key.0, "v").unwrap().as_deref(), Some(data));
        assert_eq!(user_reg_get(&key.0, "other").unwrap(), None, "no such value");
        user_reg_delete(&key.0, "v").unwrap();
        assert_eq!(user_reg_get(&key.0, "v").unwrap(), None);
        user_reg_delete(&key.0, "v").unwrap(); // deleting a missing value is fine
    }
```

Run: `cargo test -j 2 user_registry_strings_round_trip`. Expected: FAIL to compile.

- [ ] **Step 2: Implement** (in `platform/win.rs`, before `#[cfg(test)]`; extend the `Foundation` import with `ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR`)

```rust
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn win32(e: WIN32_ERROR) -> io::Result<()> {
    if e == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(e.0 as i32))
    }
}

/// A `REG_SZ` value under `HKEY_CURRENT_USER\<key>`; `None` if the key or
/// the value doesn't exist.
pub fn user_reg_get(key: &str, name: &str) -> io::Result<Option<String>> {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let (k, n) = (wide(key), wide(name));
    let get = |buf: Option<&mut [u16]>, len: &mut u32| unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(k.as_ptr()),
            PCWSTR(n.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            buf.map(|b| b.as_mut_ptr().cast()),
            Some(std::ptr::from_mut(len)),
        )
    };
    // The value may grow between asking its size and reading it: retry.
    for _ in 0..3 {
        let mut len = 0u32;
        let r = get(None, &mut len);
        if r == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        win32(r)?;
        let mut buf = vec![0u16; (len as usize).div_ceil(2)];
        let r = get(Some(&mut buf), &mut len);
        if r == ERROR_MORE_DATA {
            continue;
        }
        if r == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        win32(r)?;
        let chars = ((len as usize) / 2).min(buf.len());
        let s = &buf[..chars];
        let s = s.strip_suffix(&[0]).unwrap_or(s);
        return Ok(Some(String::from_utf16_lossy(s)));
    }
    Err(io::Error::other("registry value kept changing"))
}

/// Set a `REG_SZ` value under `HKEY_CURRENT_USER\<key>` (the key is created
/// if missing).
pub fn user_reg_set(key: &str, name: &str, data: &str) -> io::Result<()> {
    use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
    let (k, n, d) = (wide(key), wide(name), wide(data));
    win32(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(k.as_ptr()),
            PCWSTR(n.as_ptr()),
            REG_SZ.0,
            Some(d.as_ptr().cast()),
            (d.len() * 2) as u32,
        )
    })
}

/// Remove a value under `HKEY_CURRENT_USER\<key>`; a missing one is fine.
pub fn user_reg_delete(key: &str, name: &str) -> io::Result<()> {
    use windows::Win32::System::Registry::{RegDeleteKeyValueW, HKEY_CURRENT_USER};
    let (k, n) = (wide(key), wide(name));
    let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr())) };
    if r == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    win32(r)
}
```

Run: `cargo test -j 2 user_registry_strings_round_trip`. Expected: PASS.

- [ ] **Step 3: Failing tests for the autostart rules** (create `src-tauri/src/autostart.rs`; add `mod autostart;` to `lib.rs` before `mod background;`)

```rust
//! Start with Windows (Decision 11): Sweep's value under HKCU\…\Run, kept
//! in step with Settings → autostart. A start at sign-in passes
//! `--background` and opens no window.

use std::path::Path;

use crate::platform;

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Same name the Tauri NSIS uninstaller removes (`${PRODUCTNAME}`).
pub const RUN_VALUE: &str = "Sweep";
pub const BACKGROUND_ARG: &str = "--background";

/// The Run value's data: start in the tray, without a window.
pub fn run_command(exe: &Path) -> String {
    todo!()
}

/// Was this process started by the Run value? `args[0]` is the exe.
pub fn launched_in_background<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    todo!()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Keep,
    Set(String),
    Delete,
}

/// What to do to the Run value, now `current`, so autostart is `want`.
pub fn change(current: Option<&str>, want: bool, command: &str) -> Change {
    todo!()
}

/// Debug builds, and any exe in a `…	arget\debug` or `…	arget
elease`
/// folder, leave the Run key alone unless `SWEEP_DEV_AUTOSTART=1`: a sign-in
/// must never start a build out of the repo (Decision 11).
pub fn may_touch_registry(debug_build: bool, exe: &Path, dev_opt_in: Option<&str>) -> bool {
    todo!()
}

/// Make the Run value match `want` for this exe.
pub fn apply(want: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let opt_in = std::env::var("SWEEP_DEV_AUTOSTART").ok();
    if !may_touch_registry(cfg!(debug_assertions), &exe, opt_in.as_deref()) {
        return Ok(());
    }
    apply_at(RUN_KEY, want, &run_command(&exe))
}

fn apply_at(key: &str, want: bool, command: &str) -> Result<(), String> {
    let current = platform::user_reg_get(key, RUN_VALUE).map_err(|e| e.to_string())?;
    match change(current.as_deref(), want, command) {
        Change::Keep => Ok(()),
        Change::Set(c) => platform::user_reg_set(key, RUN_VALUE, &c),
        Change::Delete => platform::user_reg_delete(key, RUN_VALUE),
    }
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_run_command_quotes_the_exe_and_asks_for_the_tray() {
        assert_eq!(
            run_command(Path::new(r"C:\Program Files\Sweep\Sweep.exe")),
            r#""C:\Program Files\Sweep\Sweep.exe" --background"#
        );
    }

    #[test]
    fn background_launch_is_read_from_the_arguments_after_the_exe() {
        assert!(launched_in_background(["sweep.exe", "--background"]));
        assert!(!launched_in_background(["sweep.exe"]));
        assert!(!launched_in_background(["--background"]), "argv[0] is the exe, not a flag");
        assert!(!launched_in_background(["sweep.exe", "--background=no"]));
    }

    #[test]
    fn change_writes_only_what_differs() {
        let cmd = r#""C:\s.exe" --background"#;
        assert_eq!(change(Some(cmd), true, cmd), Change::Keep);
        assert_eq!(change(None, true, cmd), Change::Set(cmd.into()));
        assert_eq!(change(Some(r#""D:\old.exe" --background"#), true, cmd), Change::Set(cmd.into()));
        assert_eq!(change(Some(cmd), false, cmd), Change::Delete);
        assert_eq!(change(None, false, cmd), Change::Keep);
    }

    #[test]
    fn debug_builds_and_repo_builds_need_the_opt_in() {
        let installed = Path::new(r"C:\Program Files\Sweep\Sweep.exe");
        let debug = Path::new(r"C:
epos\sweep\src-tauri	arget\debug\sweep.exe");
        let release = Path::new(r"C:
epos\sweep\src-tauri\Target\Release\sweep.exe");
        assert!(may_touch_registry(false, installed, None));
        assert!(!may_touch_registry(true, installed, None), "a debug build");
        assert!(!may_touch_registry(false, release, None), "a release build run from the repo");
        assert!(!may_touch_registry(false, debug, None));
        assert!(!may_touch_registry(true, debug, Some("0")));
        assert!(may_touch_registry(true, debug, Some("1")));
        assert!(may_touch_registry(false, release, Some("1")));
    }

    #[test]
    fn apply_sets_keeps_and_removes_the_value() {
        let key = crate::testutil::TestKey::new();
        let cmd = r#""C:\s.exe" --background"#;
        apply_at(&key.0, true, cmd).unwrap();
        assert_eq!(platform::user_reg_get(&key.0, RUN_VALUE).unwrap().as_deref(), Some(cmd));
        apply_at(&key.0, true, cmd).unwrap();
        apply_at(&key.0, false, cmd).unwrap();
        assert_eq!(platform::user_reg_get(&key.0, RUN_VALUE).unwrap(), None);
    }
}
```

Run: `cargo test -j 2 autostart::`. Expected: FAIL (`not yet implemented`).

- [ ] **Step 4: Implement the rules**

```rust
pub fn run_command(exe: &Path) -> String {
    format!("\"{}\" {BACKGROUND_ARG}", exe.display())
}

pub fn launched_in_background<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().skip(1).any(|a| a.as_ref() == BACKGROUND_ARG)
}

pub fn change(current: Option<&str>, want: bool, command: &str) -> Change {
    match (want, current) {
        (true, Some(c)) if c == command => Change::Keep,
        (true, _) => Change::Set(command.to_string()),
        (false, Some(_)) => Change::Delete,
        (false, None) => Change::Keep,
    }
}

pub fn may_touch_registry(debug_build: bool, exe: &Path, dev_opt_in: Option<&str>) -> bool {
    if dev_opt_in == Some("1") {
        return true;
    }
    let in_repo = exe.parent().is_some_and(|d| {
        let d = d.to_string_lossy().to_ascii_lowercase();
        d.ends_with(r"	arget\debug") || d.ends_with(r"	arget
elease")
    });
    !debug_build && !in_repo
}
```

Run: `cargo test -j 2 autostart::`. Expected: PASS.

- [ ] **Step 5: Saving settings applies autostart** (`clean_cmds.rs`)

```rust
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
```

- [ ] **Step 6: Run everything, mark dead code, commit**

Run: `cargo test -j 2`, `cargo clippy -j 2 --all-targets -- -D warnings`. Mark `launched_in_background` (and anything else clippy names) `// step 3: used from Task 7`.

```bash
git add src-tauri/src/autostart.rs src-tauri/src/platform/win.rs src-tauri/src/testutil.rs src-tauri/src/clean_cmds.rs src-tauri/src/lib.rs
git commit -m "feat(autostart): keep the Run value in step with settings"
```

---

### Task 6: App state: quit instead of close, scan origins, schedule record

**Files:** Modify `src-tauri/src/clean_cmds.rs`, `src-tauri/src/lib.rs`.

This task renames the guard to what it will mean (quit), adds the "quitting" refusal, factors the scan thread into `start_scan(origin)`, and moves the clean's ending into a drop guard. The window still refuses to close mid-clean until Task 7 replaces that handler. One visible change until Task 9: the page's "Stop after current items and close" button (shown after a refused close) now only stops the clean, because `clean_cancel` no longer takes `close`. Task 9 removes the button.

- [ ] **Step 1: Rename the four guard tests (assertions unchanged) and add the new failing tests**

In `clean_cmds.rs`'s `tests`, rename (find and replace inside these tests only):
- `closing_is_blocked_only_while_cleaning` → `exiting_is_blocked_only_while_cleaning`, `blocks_close` → `blocks_exit`.
- `stop_sets_the_clean_flag_only_while_cleaning`: `close_after_clean` → `quit_after_clean`. Message strings: "no close now" → "no quit now", "stop alone never closes" → "stop alone never quits", "the close waits" → "the quit waits", "the close happens when the clean ends" → "the quit happens when the clean ends".
- `close_asked_when_idle_happens_at_once` → `quit_asked_when_idle_happens_at_once`.
- `a_close_request_is_used_once` → `a_quit_request_is_used_once`: `close_after_clean` → `quit_after_clean`. Messages: "a later clean must not close the window" → "a later clean must not quit", "idle: close at once" → "idle: quit at once", "the immediate close used the request" → "the immediate quit used the request".

Every `assert!`/`assert_eq!` keeps its condition. Then add:

```rust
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
```

Add to the test module's imports: `use crate::reminder::ScheduleState;` (if not already in scope through `super::*`).

Run: `cargo test -j 2 clean_cmds::tests`. Expected: FAIL to compile (`blocks_exit`, `request_quit`, `is_idle`, `update_schedule`, `run_on`, … missing).

- [ ] **Step 2: Implement the state changes**

Imports at the top of `clean_cmds.rs`: replace `use tauri::{AppHandle, Emitter, Manager, State};` with `use tauri::{AppHandle, Emitter, State};` (`Manager` was only used by `close_windows`, which goes), and add `use crate::reminder::{self, ScheduleState};`.

`AppState` fields: replace `close_when_idle` and add two fields:

```rust
    /// Set by Quit during a clean: quit once the clean has ended.
    quit_when_idle: AtomicBool,
    /// Quit was chosen: no scan or clean may start any more.
    quitting: AtomicBool,
    /// Held for each load–change–save of `schedule.json`.
    schedule_lock: Mutex<()>,
```

In `AppState::new`: `quit_when_idle: AtomicBool::new(false), quitting: AtomicBool::new(false), schedule_lock: Mutex::new(()),` (drop `close_when_idle`).

Replace `claim`, `blocks_close`, `request_stop` and `close_after_clean`:

```rust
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
```

Make `settings` crate-visible (the scheduler reads the threshold): `pub(crate) fn settings(&self) -> Result<Settings, String>`.

`scan_cancel` uses the helper:

```rust
#[tauri::command]
pub fn scan_cancel(state: State<'_, Arc<AppState>>) {
    state.cancel_scan();
}
```

`clean_cancel` loses `close` (closing the window no longer needs a clean to stop):

```rust
/// Stop the running clean after the items already started ("Stopped by
/// you" for the rest).
#[tauri::command]
pub fn clean_cancel(state: State<'_, Arc<AppState>>) {
    let _ = state.request_stop(false);
}
```

Delete `close_windows`.

- [ ] **Step 3: `start_scan` with an origin**

Add above `scan_start` and replace `scan_start`:

```rust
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
    // Task 8 replaces this no-op with `schedule::scan_ended`.
    start_scan(app, state.inner().clone(), scan_id, ScanOrigin::User, |_, _, _| {})
}
```

- [ ] **Step 4: The clean ends inside its worker**

Add next to `IdleOnDrop`:

```rust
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
        if self.st.quit_after_clean() {
            self.app.exit(0);
        }
    }
}
```

In `clean`, replace the start of the function up to `spawn_blocking(move || {` and the end after `.await`:

```rust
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
        // … body unchanged from here down to `CleanResponse { results, notes }` …
    })
    .await
    .map_err(|e| format!("clean task failed: {e}"))
}
```

The `after` tuple, the `clean-done` emit and the `close_after_clean` block after `.await` are removed. Their work now happens in `CleanEndOnDrop`.

- [ ] **Step 5: `lib.rs` follows the rename**

In `on_window_event`, `blocks_close()` → `blocks_exit()`. Task 7 replaces this handler.

- [ ] **Step 6: Run everything, mark dead code, commit**

Run: `cargo test -j 2`, `cargo clippy -j 2 --all-targets -- -D warnings`. Expected: all pass. That includes every step-1/2 test, and the four renamed guard tests with unchanged assertions. Mark the items clippy names as unused (`request_quit`, `is_idle`, `schedule_state`, `pre_ticked_total`, `ScanOrigin::Tray`/`Daily` if named) with `// step 3: used from Task 7` or `Task 8`.

Check by eye that no test assertion was weakened:

```bash
git diff -U0 src-tauri/src/clean_cmds.rs | grep -E '^-\s*assert' 
```

Expected: only lines whose `+` twin differs by the close→quit renames.

```bash
git add src-tauri/src/clean_cmds.rs src-tauri/src/lib.rs
git commit -m "feat(state): quit guard, scan origins, schedule record; clean ends in its worker"
```

---

### Task 7: Window, toasts, tray, single instance

**Files:** Create `src-tauri/src/window.rs`, `src-tauri/src/toast.rs`, `src-tauri/src/tray.rs`. Modify `src-tauri/src/lib.rs`, `src-tauri/tauri.conf.json`.

These are thin wrappers over Tauri. Their rules are tested in Tasks 3, 5 and 6. Task 7 checks them with a build and a short smoke run.

- [ ] **Step 1: `tauri.conf.json`**: the window is built on demand

In `app.windows[0]`, add the first two keys:

```json
      {
        "label": "main",
        "create": false,
        "title": "Sweep",
```

(the rest of the window entry is unchanged).

- [ ] **Step 2: `window.rs`**

```rust
//! The one main window (Decision 15). Closing it destroys it and its
//! WebView2 processes; Sweep stays in the tray. Opening builds it again from
//! `tauri.conf.json`, and the page loads the saved results at once.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Manager, WebviewWindowBuilder};

pub const MAIN: &str = "main";

/// A build is under way: a second open must not build a second window.
static BUILDING: AtomicBool = AtomicBool::new(false);

pub fn is_open(app: &AppHandle) -> bool {
    app.get_webview_window(MAIN).is_some()
}

/// Show the window, building it if it was closed. Safe from any thread:
/// the build runs on a thread of its own (on Windows a window built inside
/// an event handler or a synchronous command deadlocks).
pub fn open(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    if BUILDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        // Built by an open that finished just before this one claimed
        // `BUILDING`: show that one instead of building a second.
        if let Some(w) = app.get_webview_window(MAIN) {
            BUILDING.store(false, Ordering::SeqCst);
            let _ = w.set_focus();
            return;
        }
        let built = app
            .config()
            .app
            .windows
            .iter()
            .find(|w| w.label == MAIN)
            .cloned()
            .ok_or_else(|| "no main window in tauri.conf.json".to_string())
            .and_then(|cfg| {
                WebviewWindowBuilder::from_config(&app, &cfg)
                    .and_then(|b| b.build())
                    .map_err(|e| e.to_string())
            });
        BUILDING.store(false, Ordering::SeqCst);
        match built {
            Ok(w) => {
                let _ = w.set_focus();
            }
            Err(e) => eprintln!("Sweep: couldn't open the window: {e}"),
        }
    });
}
```

- [ ] **Step 3: `toast.rs`**

```rust
//! Toasts. A click on one (while it is on screen) opens Sweep's window
//! (Decision 13). No buttons.

use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

/// Register the click handler. Call in setup, before any toast: the plugin
/// reports clicks only once a handler exists.
pub fn init(app: &AppHandle) {
    let h = app.clone();
    let _ = app.notification().on_action(move |_| crate::window::open(&h));
}

pub fn show(app: &AppHandle, title: &str, body: &str) {
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        eprintln!("Sweep: toast: {e}");
    }
}
```

- [ ] **Step 4: `tray.rs`** (Rescan now joins in Task 8)

```rust
//! Tray icon and menu (spec: Background): Open, Pause reminders (24 h /
//! until resumed), Resume, Quit. A left click opens the window. The tooltip
//! shows the pre-ticked total of the latest results.

use std::sync::Arc;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::clean_cmds::AppState;
use crate::model::now_secs;
use crate::reminder::{self, DAY, UNTIL_RESUMED};

pub const ID: &str = "main";

/// The items whose enabled state follows the pause (Decision 8).
pub struct PauseItems {
    day: MenuItem<Wry>,
    forever: MenuItem<Wry>,
    resume: MenuItem<Wry>,
}

pub fn build(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Sweep", true, None::<&str>)?;
    let day = MenuItem::with_id(app, "pause-day", "Pause reminders for 24 hours", true, None::<&str>)?;
    let forever = MenuItem::with_id(app, "pause-forever", "Pause reminders until I resume", true, None::<&str>)?;
    let resume = MenuItem::with_id(app, "resume", "Resume reminders", false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Sweep", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &PredefinedMenuItem::separator(app)?,
            &day,
            &forever,
            &resume,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    let mut tray = TrayIconBuilder::with_id(ID)
        .tooltip("Sweep")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| on_menu(app, e.id.as_ref()))
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                crate::window::open(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    app.manage(PauseItems { day, forever, resume });
    Ok(())
}

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        "open" => crate::window::open(app),
        "pause-day" => set_pause(app, Some(now_secs() + DAY)),
        "pause-forever" => set_pause(app, Some(UNTIL_RESUMED)),
        "resume" => set_pause(app, None),
        "quit" => quit(app),
        _ => {}
    }
}

/// Saved off the event-loop thread (the save syncs to disk).
fn set_pause(app: &AppHandle, until: Option<i64>) {
    let app = app.clone();
    std::thread::spawn(move || {
        let st = app.state::<Arc<AppState>>().inner().clone();
        match st.update_schedule(|s| s.paused_until = until) {
            Ok(s) => show_pause(&app, s.paused(now_secs())),
            Err(e) => crate::toast::show(&app, "Sweep", &format!("Couldn't change reminders: {e}")),
        }
    });
}

/// Enable the items that make sense for `paused`.
pub fn show_pause(app: &AppHandle, paused: bool) {
    if let Some(p) = app.try_state::<PauseItems>() {
        let _ = p.day.set_enabled(!paused);
        let _ = p.forever.set_enabled(!paused);
        let _ = p.resume.set_enabled(paused);
    }
}

/// Quit (Decision 6): at once, unless a clean runs; then after it.
fn quit(app: &AppHandle) {
    let st = app.state::<Arc<AppState>>().inner().clone();
    if st.request_quit() {
        app.exit(0);
    } else {
        crate::toast::show(
            app,
            "Sweep will quit soon",
            "It stops after the items being cleaned now, then quits.",
        );
    }
}

/// After a scan or clean (the results are in memory then): recount the
/// pre-ticked total, keep it as `lastTotal` and show it. Off the calling
/// thread: the save syncs to disk.
pub fn refresh_total(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let st = app.state::<Arc<AppState>>().inner().clone();
        let total = st.pre_ticked_total().ok().flatten();
        let _ = st.update_schedule(|s| s.last_total = total);
        show_total(&app, total);
    });
}

/// Put `total` in the tooltip (at start: `lastTotal`, no results loaded).
pub fn show_total(app: &AppHandle, total: Option<u64>) {
    if let Some(t) = app.tray_by_id(ID) {
        let _ = t.set_tooltip(Some(reminder::tooltip(total)));
    }
}
```

- [ ] **Step 5: `lib.rs`**

Add `mod toast;`, `mod tray;` and `mod window;` (alphabetical with the others). Replace `run()`:

```rust
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        // First plugin (Decision 12): a second start opens this instance's
        // window instead; a second start at sign-in does nothing.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if !autostart::launched_in_background(&argv) {
                window::open(app);
            }
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(SharedScan::default())
        .manage(Arc::new(AppState::new({
            let store = Store::new(Store::default_dir());
            store.remove_stale_temp_files();
            store
        })))
        .setup(|app| {
            toast::init(app.handle());
            tray::build(app)?;
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let st = handle.state::<Arc<AppState>>().inner().clone();
                // Unreadable settings: leave the Run value as it is.
                if let Ok(s) = st.settings() {
                    if let Err(e) = autostart::apply(s.autostart) {
                        eprintln!("Sweep: start with Windows: {e}");
                    }
                }
                if let Ok(s) = st.schedule_state() {
                    tray::show_pause(&handle, s.paused(model::now_secs()));
                    tray::show_total(&handle, s.last_total);
                }
            });
            // A start at sign-in (`--background`) creates no window at all.
            let args = std::env::args_os().map(|a| a.to_string_lossy().into_owned());
            if !autostart::launched_in_background(args) {
                window::open(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // … unchanged list …
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");
    app.run(|app, event| {
        if let tauri::RunEvent::ExitRequested { code, api, .. } = event {
            if !app.state::<Arc<AppState>>().exit_allowed(code) {
                api.prevent_exit();
            }
        }
    });
}
```

Remove the `.on_window_event(…)` block: closing the window is never refused now. Replace `use tauri::{Emitter, Manager};` with `use tauri::Manager;`. Remove the `// step 3: used from Task 7` marks that now have users (`launched_in_background`, `request_quit`, `schedule_state`, …).

- [ ] **Step 6: Build, lint, test**

Run: `cargo test -j 2`, `cargo clippy -j 2 --all-targets -- -D warnings`, then from the repo root `npm run build`.
Expected: all pass.

- [ ] **Step 7: Smoke run**

```powershell
$env:CARGO_BUILD_JOBS = "2"
npx tauri build --debug --no-bundle
& ".\src-tauri\target\debug\sweep.exe"
```

Expected:
- The window opens with the last results. A Sweep icon is in the tray.
- Close the window. The icon stays, and `Get-Process sweep` still lists the process.
- Left-click the icon. The window comes back with the results.
- Run `& ".\src-tauri\target\debug\sweep.exe"` again. No second icon appears, and the existing window comes to the front.
- Choose **Quit Sweep** from the tray menu. The process ends.
- Run `& ".\src-tauri\target\debug\sweep.exe" --background`. Only the tray icon appears, no window.
- Quit again.

- [ ] **Step 8: Commit**

```bash
git add src-tauri/src/window.rs src-tauri/src/toast.rs src-tauri/src/tray.rs src-tauri/src/lib.rs src-tauri/tauri.conf.json src-tauri/src/autostart.rs src-tauri/src/clean_cmds.rs
git commit -m "feat(tray): tray icon and menu, single instance, window built on demand; quit guard replaces close guard"
```

---

### Task 8: Daily background rescan, reminders, Rescan now, tooltip

**Files:** Create `src-tauri/src/schedule.rs`. Modify `src-tauri/src/tray.rs`, `src-tauri/src/clean_cmds.rs`, `src-tauri/src/lib.rs`.

- [ ] **Step 1: The guard test first** (create `src-tauri/src/schedule.rs` with only this, add `mod schedule;` to `lib.rs`)

```rust
#[cfg(test)]
mod tests {
    /// The text of `start_scan`, from its signature to its closing brace.
    fn start_scan_body() -> &'static str {
        let src = include_str!("clean_cmds.rs");
        let from = src.find("pub fn start_scan(").expect("start_scan exists");
        // Its closing brace is the first `}` at the start of a line (CRLF or LF).
        let len = src[from..].find("\n}").expect("start_scan ends");
        &src[from..from + len + 2]
    }

    /// Decision 1, made structural: the background modules, and the one
    /// function of `clean_cmds.rs` a daily scan runs, never name anything
    /// that cleans or deletes. A daily scan reaches only `start_scan`
    /// (scan, save, record).
    #[test]
    fn background_modules_never_reach_a_clean_or_a_delete() {
        let modules = [
            ("schedule.rs", include_str!("schedule.rs")),
            ("reminder.rs", include_str!("reminder.rs")),
            ("tray.rs", include_str!("tray.rs")),
            ("toast.rs", include_str!("toast.rs")),
            ("window.rs", include_str!("window.rs")),
            ("background.rs", include_str!("background.rs")),
            ("autostart.rs", include_str!("autostart.rs")),
            // The one function of clean_cmds.rs the background path runs.
            ("clean_cmds.rs: start_scan", start_scan_body()),
        ];
        let banned = [
            "clean::",
            "run_clean",
            "clean_cmds::clean",
            "delete::",
            "remove_dir",
            "remove_file",
            "claim_clean",
            ".clean(",
        ];
        for (name, src) in modules {
            let code = src.split("#[cfg(test)]").next().unwrap_or_default();
            assert!(!code.trim().is_empty(), "{name}: nothing to check");
            for b in banned {
                assert!(!code.contains(b), "{name} names `{b}`: background code must never clean or delete");
            }
        }
    }
}
```

Run: `cargo test -j 2 background_modules_never_reach`. Expected: FAIL only with "schedule.rs: nothing to check" (the file has no code yet); every other module passes (Tasks 3–7 kept to the rule). After Step 2 it passes, and it stays as a tripwire for every later change.

- [ ] **Step 2: The scheduler** (above the tests in `schedule.rs`)

```rust
//! The daily background rescan and its reminder (spec: Background).
//! A background scan only scans (Decision 1): it never cleans, and nothing
//! it does can delete. The rules live in `reminder.rs`; this file applies
//! them.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use crate::clean_cmds::{start_scan, AppState, ScanEnd, ScanOrigin};
use crate::model::now_secs;
use crate::reminder::{self, Step, CHECK_SECS, FIRST_CHECK_SECS, RETRY_SECS};
use crate::{toast, tray, window};

/// Start the scheduler thread: first check soon after start, then hourly.
pub fn start(app: AppHandle) {
    let _ = std::thread::Builder::new().name("sweep-schedule".into()).spawn(move || {
        let mut wait = FIRST_CHECK_SECS;
        loop {
            std::thread::sleep(Duration::from_secs(wait.max(60) as u64));
            wait = tick(&app);
        }
    });
}

/// One check; returns how many seconds until the next.
fn tick(app: &AppHandle) -> i64 {
    let st = app.state::<Arc<AppState>>().inner().clone();
    let now = now_secs();
    let Ok(s) = st.schedule_state() else { return RETRY_SECS };
    // An expired 24-hour pause shows as resumed (Decision 8).
    tray::show_pause(app, s.paused(now));
    match reminder::next_step(now, s.last_scan_at, window::is_open(app), !st.is_idle()) {
        Step::Wait(secs) => secs,
        // Refused (a scan or clean started meanwhile, settings unreadable):
        // tried again soon.
        Step::Scan => match start_scan(app.clone(), st, new_scan_id("daily"), ScanOrigin::Daily, scan_ended) {
            Ok(()) => CHECK_SECS,
            Err(_) => RETRY_SECS,
        },
    }
}

fn new_scan_id(origin: &str) -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{origin}-{nanos}-{}", N.fetch_add(1, Ordering::Relaxed))
}

/// After any scan: the tooltip shows the new total; a daily scan may remind;
/// a scan the user asked for (tray, or the page's Rescan once the window is
/// gone) reports its result (Decisions 9, 10). `notify` never toasts while
/// the window is open.
pub fn scan_ended(app: &AppHandle, st: &Arc<AppState>, end: ScanEnd) {
    tray::refresh_total(app);
    if end.cancelled {
        return;
    }
    match end.origin {
        ScanOrigin::Daily => notify(app, st, false),
        ScanOrigin::User | ScanOrigin::Tray => notify(app, st, true),
    }
}

/// `asked`: the user chose Rescan now, so the result is shown whatever the
/// total. Never while the window is open: the page shows it.
fn notify(app: &AppHandle, st: &Arc<AppState>, asked: bool) {
    if window::is_open(app) {
        return;
    }
    let (Ok(settings), Ok(Some(total))) = (st.settings(), st.pre_ticked_total()) else { return };
    let now = now_secs();
    let threshold = reminder::threshold_bytes(settings.reminder_gb);
    let mut due = false;
    let saved = st.update_schedule(|s| {
        if let Some(next) = reminder::remind(s, total, threshold, now) {
            *s = next;
            due = true;
        }
    });
    // A reminder that couldn't be recorded isn't shown: it would repeat.
    if asked || (due && saved.is_ok()) {
        toast::show(app, &reminder::toast_title(total), "Click to review what Sweep can reclaim.");
    }
}

/// "Rescan now" in the tray (Decision 9).
pub fn rescan_now(app: &AppHandle) {
    if window::is_open(app) {
        window::open(app);
        let _ = app.emit_to(window::MAIN, "rescan-requested", ());
        return;
    }
    let st = app.state::<Arc<AppState>>().inner().clone();
    if let Err(e) = start_scan(app.clone(), st, new_scan_id("tray"), ScanOrigin::Tray, scan_ended) {
        toast::show(app, "Sweep", &e);
    }
}
```

- [ ] **Step 3: Wire it**

`tray.rs`:
- Add `let rescan = MenuItem::with_id(app, "rescan", "Rescan now", true, None::<&str>)?;` after `open`.
- Put `&rescan` after `&open` in the menu.
- In `on_menu`, add `"rescan" => crate::schedule::rescan_now(app),`.
- Update the module doc comment to list Rescan now.

`clean_cmds.rs`:
- In `scan_start`, replace the no-op closure and its comment with `crate::schedule::scan_ended`.
- In `CleanEndOnDrop::drop`, add `crate::tray::refresh_total(&self.app);` after the `clean-done` emit.

`lib.rs`, at the end of the setup thread (after the `schedule_state` block):

```rust
                schedule::start(handle.clone());
```

- [ ] **Step 4: Remove every dead-code mark**

```bash
grep -rn "step 3: used from" src
```

Remove each line it prints. Expected afterwards: no output, and `cargo clippy -j 2 --all-targets -- -D warnings` passes. If clippy names an item as unused now, it really is unused: delete it, don't re-mark it.

- [ ] **Step 5: Run everything**

Run: `cargo test -j 2`, `cargo clippy -j 2 --all-targets -- -D warnings`. Expected: pass, including `background_modules_never_reach_a_clean_or_a_delete`.

- [ ] **Step 6: Commit**

```bash
git add src-tauri/src/schedule.rs src-tauri/src/tray.rs src-tauri/src/clean_cmds.rs src-tauri/src/lib.rs src-tauri/src/reminder.rs src-tauri/src/store.rs src-tauri/src/background.rs src-tauri/src/autostart.rs src-tauri/src/proc.rs src-tauri/src/platform/win.rs
git commit -m "feat(schedule): daily background rescan, reminder toast, Rescan now, tray tooltip"
```

---

### Task 9: Frontend: settings, tray Rescan, no close offer

**Files:** Modify `src/api.ts`, `src/clean/CleanView.tsx`, `src/clean/CleanView.test.tsx`, `src/clean/SettingsPanel.tsx`, `src/clean/SettingsPanel.test.tsx`, `src/components/Titlebar.tsx`.

- [ ] **Step 1: Failing tests**

`SettingsPanel.test.tsx`, add:

```tsx
test("start with Windows and the reminder threshold are saved", async () => {
  h.api.getSettings.mockResolvedValueOnce({
    roots: [],
    nameExclusions: [],
    pathExclusions: [],
    ageDays: 30,
    dryRun: false,
    autostart: true,
    reminderGb: 20,
  });
  h.api.setSettings.mockResolvedValue(undefined);
  const onClose = vi.fn();
  render(<SettingsPanel onClose={onClose} />);
  const auto = (await screen.findByLabelText(/Start Sweep in the tray/)) as HTMLInputElement;
  expect(auto.checked).toBe(true);
  fireEvent.click(auto);
  const remind = screen.getByLabelText(/Remind me when/) as HTMLInputElement;
  expect(remind.value).toBe("20");
  fireEvent.change(remind, { target: { value: "35" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(expect.objectContaining({ autostart: false, reminderGb: 35 }));
});

test.each([
  ["0", 1],
  ["", 1],
  ["2.5", 2],
])("a reminder threshold typed as %j is saved as %i GB", async (typed, saved) => {
  h.api.getSettings.mockResolvedValueOnce({
    roots: [],
    nameExclusions: [],
    pathExclusions: [],
    ageDays: 30,
    dryRun: false,
    autostart: true,
    reminderGb: 20,
  });
  h.api.setSettings.mockResolvedValue(undefined);
  const onClose = vi.fn();
  render(<SettingsPanel onClose={onClose} />);
  const remind = (await screen.findByLabelText(/Remind me when/)) as HTMLInputElement;
  // The field keeps what is typed (clearing it to type a new number works).
  fireEvent.change(remind, { target: { value: typed } });
  expect(remind.value).toBe(typed);
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(expect.objectContaining({ reminderGb: saved }));
});
```

`CleanView.test.tsx`:
- In `h`, replace `closeBlocked: null as null | (() => void),` with `rescan: null as null | (() => void),`.
- In the `events` mock, replace `onCloseBlocked` with:

```tsx
    onRescanRequested: (cb: () => void) => {
      h.rescan = cb;
      return Promise.resolve(() => {});
    },
```

- Delete the two tests `closing mid-clean explains why the window stays open` and `closing mid-clean offers to stop after the current items and close`. The window no longer refuses to close (Decision 6). The guard against ending the process mid-delete is tested in Rust (Task 6).
- In `a running clean can be stopped after the current items` and `a clean already running when the page loads is shown, stoppable, until it ends`, replace `expect(h.api.cleanCancel).toHaveBeenCalledWith(false);` with `expect(h.api.cleanCancel).toHaveBeenCalledWith();` (still an exact-argument check: no arguments now).
- Add:

```tsx
test("Rescan now in the tray starts a scan when Sweep is idle", async () => {
  render(<CleanView />);
  await waitFor(() => expect(h.rescan).not.toBeNull());
  act(() => h.rescan!());
  expect(h.scan!.start).toHaveBeenCalledTimes(1);
});

test("Rescan now in the tray is ignored while the confirm dialog is open", async () => {
  render(<CleanView />);
  await confirm();
  act(() => h.rescan!());
  expect(h.scan!.start).not.toHaveBeenCalled();
});

test("Rescan now in the tray is ignored while Settings is open", async () => {
  render(<CleanView />);
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  await screen.findByRole("dialog", { name: "Settings" });
  act(() => h.rescan!());
  expect(h.scan!.start).not.toHaveBeenCalled();
});

test("Rescan now in the tray is ignored while a clean runs", async () => {
  let finish!: (r: CleanResponse) => void;
  h.api.clean.mockReturnValue(new Promise((r) => (finish = r)));
  render(<CleanView />);
  await confirm();
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  await waitFor(() => expect(h.api.clean).toHaveBeenCalled());
  act(() => h.rescan!());
  expect(h.scan!.start).not.toHaveBeenCalled();
  await act(async () => finish({ results: [], notes: [] }));
});
```

In `beforeEach`, add `h.rescan = null;`.

Run: `npm test`. Expected: the new tests FAIL (no label "Start Sweep in the tray", no `onRescanRequested` listener).

- [ ] **Step 2: `api.ts`**

```ts
  /** Start no further item of the running clean. */
  cleanCancel: () => invoke<void>("clean_cancel"),
```

In `events`, remove `onCloseBlocked` and add:

```ts
  /** "Rescan now" was chosen in the tray while this window is open. */
  onRescanRequested: on<null>("rescan-requested"),
```

- [ ] **Step 3: `CleanView.tsx`**

- Remove the `closeOffer` state, its `useEffect` (the `onCloseBlocked` listener), and the `{closeOffer && (…)}` button in the error block.
- `stopClean` loses its parameter:

```tsx
  async function stopClean() {
    setStopping(true);
    try {
      await api.cleanCancel();
    } catch (e) {
      setError(String(e));
    }
  }
```

- In `reclaim`'s `finally` and in the attached clean's `ended()`, remove `setCloseOffer(false);`.
- The Stop button: `onClick={() => void stopClean()}`.
- Handle the tray's Rescan now. Put it after `const busy = …`:

```tsx
  // "Rescan now" from the tray: the page's own Rescan, unless something is
  // in the way (a dialog open, a scan or clean running).
  const rescanFromTray = useRef<() => void>(() => {});
  rescanFromTray.current = () => {
    if (busy || confirming || showSettings) return;
    setError(null);
    void scan.start().catch((e) => setError(String(e)));
  };
  useEffect(() => {
    const off = events.onRescanRequested(() => rescanFromTray.current());
    return () => void off.then((f) => f());
  }, []);
```

- [ ] **Step 4: `SettingsPanel.tsx`**

The threshold is held as typed text and turned into whole GB (at least 1) only on Save: clamping on every keystroke would turn a cleared field into 1, and a fraction would make the backend's `u32` refuse the whole Save.

Add the state next to `names`/`paths`:

```tsx
  const [remind, setRemind] = useState("");
```

In `load`, after `setPaths(…)`: `setRemind(String(v.reminderGb));`

In `save`, build `next` with the threshold:

```tsx
    const next: Settings = {
      ...s,
      nameExclusions: lines(names),
      pathExclusions: lines(paths),
      reminderGb: Math.max(1, Math.floor(Number(remind)) || 1),
    };
```

After the Dry run checkbox label:

```tsx
        <label>
          <input
            type="checkbox"
            checked={s.autostart}
            onChange={(e) => setS({ ...s, autostart: e.target.checked })}
          />{" "}
          Start Sweep in the tray when I sign in to Windows
        </label>
        <label htmlFor="remind">Remind me when at least this much can be reclaimed (GB)</label>
        <input
          id="remind"
          type="number"
          min={1}
          step={1}
          value={remind}
          onChange={(e) => setRemind(e.target.value)}
        />
```

- [ ] **Step 5: `Titlebar.tsx`**: say what Close does

```tsx
        <button
          aria-label="Close"
          title="Close (Sweep keeps running in the tray)"
          className="titlebar-close"
          onClick={() => void w.close()}
        >
```

- [ ] **Step 6: Run**

Run: `npm test`, `npm run build`.
Expected: all pass, no unused-variable errors (`setCloseOffer` gone everywhere).

- [ ] **Step 7: Commit**

```bash
git add src/api.ts src/clean/CleanView.tsx src/clean/CleanView.test.tsx src/clean/SettingsPanel.tsx src/clean/SettingsPanel.test.tsx src/components/Titlebar.tsx
git commit -m "feat(ui): autostart and reminder settings; tray Rescan; closing never refused"
```

---

### Task 10: README

**Files:** Modify `README.md`.

- [ ] **Step 1: Add a section after "Global caches", before "Safety"**

```markdown
## Tray and reminders

Sweep lives in the tray. Closing the window closes only the window: scans and
cleans keep going, and the tray icon (or **Open Sweep** in its menu) brings the
window back with the latest results. **Quit Sweep** in the tray menu ends it;
during a clean it first finishes the items already started.

Sweep starts with Windows, in the tray, without a window (turn this off in
Settings). Once a day, while the window is closed, it rescans quietly at
background priority. A background rescan never deletes anything: it only
updates the list and the tray tooltip. When what Sweep would pre-tick reaches
your reminder threshold (20 GB by default), a notification says so; click it
to open Sweep. It reminds you again only when that total has grown by 5 GB or a
week has passed. **Pause reminders** in the tray menu silences them for a day
or until you resume. **Rescan now** in the tray menu scans at once and tells
you the result.
```

- [ ] **Step 2: Commit**

```bash
git add README.md
git commit -m "docs: README covers the tray, autostart and reminders"
```

---

### Task 11: Manual verification on the owner's machine

Use a debug build without bundling (CI's command) and `SWEEP_DEV_AUTOSTART=1` only where a step says so. Close VS Code's Sweep dev session first: single instance would forward to it.

- [ ] **Step 1: Build**

```powershell
$env:CARGO_BUILD_JOBS = "2"
npm test; npm run build
npx tauri build --debug --no-bundle
```

Expected: everything passes. `tauri build` raises no crate/npm version complaint.

- [ ] **Step 2: Window and tray**

Run `.\src-tauri\target\debug\sweep.exe`.
Expected:
- The window opens with the saved results.
- The tray icon's tooltip reads "Sweep: … reclaimable", matching the sum of the pre-ticked rows. Use the page's Reclaim figure with nothing changed.

- [ ] **Step 3: Idle footprint (spec manual resource check)**

Close the window. In Task Manager → Details, check:
- `sweep.exe` is still running.
- No `msedgewebview2.exe` belongs to it. Its WebView2 group disappears within a few seconds.

Record `sweep.exe`'s memory (private working set) here, and again after Quit and a fresh `sweep.exe --background` start (no window ever opened, no results loaded). The spec's target is a few MB idle. Report both figures against it; a large gap after the window was open points at the results kept in memory (Decision 17).

- [ ] **Step 4: Reopen, single instance, background start**

- Left-click the tray icon. The window is back and renders at once.
- Start `sweep.exe` again. The same window comes to the front, and there is one tray icon.
- Quit from the tray. Start `sweep.exe --background`. Expected: a tray icon and no window.
- Start `sweep.exe --background` again. Expected: nothing happens.

- [ ] **Step 5: A daily scan, its priority, and that it deletes nothing**

1. Note `(Get-Content "$env:APPDATA\Sweep\history.jsonl" | Measure-Object -Line).Lines`.
2. Pick one pre-ticked project folder on the list and note that it exists.
3. In Settings, set "Remind me when…" to `1` and Save.
4. Quit. In `%APPDATA%\Sweep\schedule.json`, set `lastScanAt` to two days ago (`[DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - 172800`) and remove `notifiedTotal` and `notifiedAt`.
5. Start `sweep.exe --background` and wait about 2 minutes.

While it waits and scans, poll git's priority in a second PowerShell (each git call lasts milliseconds, so Task Manager can't catch it; a background scan may also take well over 2 minutes):

```powershell
while ($true) { Get-CimInstance Win32_Process -Filter "Name='git.exe'" | Select-Object ProcessId, ParentProcessId, Priority; Start-Sleep -Milliseconds 200 }
```

Expected:
- A scan runs. The `git.exe` rows whose parent is `sweep.exe` show `Priority` **6** (below normal; normal is 8). Stop the loop with Ctrl+C.
- When it ends, a toast says "Sweep: N GB reclaimable".
- Clicking the toast (while it's on screen) opens the window with the new results.
- `history.jsonl` has the same line count as in step 1, and the noted folder still exists.

- [ ] **Step 6: Repeat rules**

Quit. Set `lastScanAt` two days back again, leaving `notifiedTotal` and `notifiedAt` as written. Start `--background` and wait about 2 minutes.
Expected: the scan runs (the tooltip refreshes), and no toast appears, because the total hasn't grown by 5 GB in under 7 days.

- [ ] **Step 7: Pause and resume**

- Tray → **Pause reminders for 24 hours**. That item and "until I resume" go grey, and "Resume reminders" becomes active.
- Remove `notifiedTotal` and `notifiedAt` and set `lastScanAt` back again, then restart with `--background`. The scan runs and no toast appears.
- Tray → **Resume reminders**. The menu flips back.
- Restore the reminder threshold to 20 in Settings.

- [ ] **Step 8: Rescan now**

- With the window closed: tray → **Rescan now**. A toast shows the result even below the threshold.
- With the window open: tray → **Rescan now**. The page starts its own scan (the footer shows "Scanning…").
- With the confirm dialog open: tray → **Rescan now**. Nothing changes, and the dialog stays.

- [ ] **Step 9: Window closed mid-scan and mid-clean**

- Click Rescan, close the window at once, and reopen it from the tray while the scan still runs. The page shows the running scan and fills in, and the tooltip updates when it ends.
- Click Rescan again and close the window, this time leaving it closed. Expected: the scan finishes, the tooltip updates, and a toast shows its result (spec manual check: "a scan started then window closed still finishes and toasts").
- With Dry run **off**, tick only a throwaway project's `node_modules` (create one: `npm init -y; npm i left-pad` in a temp folder under a scan root, then run `git init` and commit, so it is clean). Reclaim, then close the window during the clean.
- Expected: the clean finishes, `history.jsonl` gets its line, and reopening shows the results without that row.

- [ ] **Step 10: Quit during a clean**

Tick two large throwaway folders (or a cache that is safe to re-download), Reclaim, then choose tray → **Quit Sweep** while the clean runs.
Expected:
- The toast "Sweep will quit soon" appears.
- The item being cleaned finishes, and the other shows "Stopped by you" in `history.jsonl`.
- Then the process ends (`Get-Process sweep` finds nothing).
- No half-deleted folder is left except one reported Partial.

- [ ] **Step 11: Autostart**

```powershell
$env:SWEEP_DEV_AUTOSTART = "1"
& ".\src-tauri\target\debug\sweep.exe"
reg query HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v Sweep
```

Expected:
- With the opt-in set: the value exists, holds `"…\target\debug\sweep.exe" --background`.
- In Settings, untick "Start Sweep in the tray…" and Save. The same query reports the value is gone.
- Tick it again and Save. The value is back.
- Untick it once more and Save, so no debug build is left registered.
- Quit, remove the variable (`Remove-Item Env:SWEEP_DEV_AUTOSTART`), and start the exe again. The Run key is not touched; check with the same query.
- Optional, on a release install: sign out and in. Expected: a tray icon and no window.

- [ ] **Step 12: Full checks**

```powershell
cd src-tauri; cargo test -j 2; cargo clippy -j 2 --all-targets -- -D warnings; cd ..
npm test; npm run build
```

Expected: all pass.

- [ ] **Step 13: Opus review of the finished work** (owner rule)

Dispatch an Opus subagent (`model: opus`), read-only, to review the step-3 diff (`git diff 2d28928..HEAD`) adversarially against this plan and the spec. Ask it to check:
- Can any path started by the scheduler, the tray or a toast reach a clean or a delete?
- Can the process exit mid-clean through Sweep's own code?
- Can a background scan run while the window is open or a clean runs?
- Can two windows or two instances appear?
- Does the Run value ever get written from a debug build without the opt-in?
- Are `schedule.json` writes lost under concurrency?
- Was any step-1/step-2 safety test weakened?
- Does CI's `tauri build --debug --no-bundle` pass?

Fold its findings in as new commits, then re-run Step 12.

- [ ] **Step 14: Report** what was observed, with any differences from the expectations above (include the idle memory figure from Step 3), and the review's findings and how they were handled.

---

## Self-review (done while writing)

- **Spec coverage (step 3 only):**

  | Spec item | Where |
  |---|---|
  | Tray icon/menu (Open, Rescan now, Pause 24 h / until resumed, Quit) | Tasks 7, 8 |
  | Tooltip shows the latest total | Tasks 7, 8 |
  | Autostart via `HKCU\…\Run`, on by default, toggleable | Tasks 2, 5, 7, 9 |
  | Single instance | Task 7 |
  | A sign-in launch creates no window | Tasks 5, 7 |
  | Closing destroys the window; reopening recreates it from `last-scan.json` | Task 7 |
  | Scans and cleans keep going with the window closed | Task 6 (`CleanEndOnDrop`), step-1 reattach |
  | Daily rescan, checked at start and hourly, timestamp kept | Tasks 3, 8; Decisions 2–4 |
  | Background mode for workers and below-normal children | Task 4 |
  | A background scan waits while a clean runs or the dialog is open | Decision 5, Tasks 3, 8 |
  | Toast at threshold (default 20 GB) on the pre-ticked total; repeat at +5 GB or 7 days; click opens the app | Tasks 3, 7, 8 |
  | Settings: reminder threshold, autostart | Tasks 2, 9 |
  | Spec test "Reminder logic: threshold, +5 GB, 7-day rules; uses pre-ticked total" | Task 3 |
  | Manual resource check | Task 11, Step 3 |
  | Window closed mid-scan still finishes and toasts | Task 11, Steps 5, 9 |

- **Never deletes:** the background path is `schedule::tick` → `start_scan` → `sweep::run_scan`, plus `schedule.json`, the tooltip and toasts. A guard test pins it (Task 8). The test `a_daily_scan_deletes_nothing` (Task 6) runs a daily-origin scan over a pre-tickable folder and checks it is still there.
- **Fail closed:**
  - Unreadable `schedule.json`: no scan this check and no toast; retried in 10 minutes.
  - A reminder that can't be recorded isn't shown.
  - Unreadable settings: no scan (`start_scan` refuses), no toast, and the Run value is left alone.
  - A registry error on Save is reported.
  - Quit never exits mid-clean, and nothing starts after Quit.
  - A pool that can't be built only loses the priority hint.
- **Existing safety tests:**
  - The four close-guard tests are renamed, with every assertion unchanged (Task 6, Step 6 diff check).
  - `cleaned_settings_trim_and_drop_blanks` gains two fields and one assertion.
  - The two UI tests of the removed close banner are removed. Their safety point is now covered by `quit_mid_clean_waits_for_it_and_refuses_new_work` and `once_quit_is_chosen_no_scan_or_clean_starts`.
  - No other existing test changes.
- **Names used across tasks:**
  - `reminder`: `ScheduleState`/`paused`/`next_step`/`Step`/`remind`/`pre_ticked_total`/`threshold_bytes`/`human_size`/`tooltip`/`toast_title`/`DAY`/`WEEK`/`GIB`/`GROWTH`/`FIRST_CHECK_SECS`/`CHECK_SECS`/`RETRY_SECS`/`UNTIL_RESUMED`.
  - `Store::load_schedule`/`save_schedule`.
  - `platform`: `enter_background_mode`/`BELOW_NORMAL_PRIORITY_CLASS`/`user_reg_get`/`user_reg_set`/`user_reg_delete`; `testutil::TestKey`.
  - `proc`: `mark_background_thread`/`on_background_thread`/`creation_flags`.
  - `background::pool`.
  - `autostart`: `RUN_KEY`/`RUN_VALUE`/`BACKGROUND_ARG`/`run_command`/`launched_in_background`/`change`/`Change`/`may_touch_registry`/`apply`/`apply_at`.
  - `AppState`: `blocks_exit`/`exit_allowed`/`request_stop(quit)`/`quit_after_clean`/`request_quit`/`cancel_scan`/`is_idle`/`schedule_state`/`update_schedule`/`pre_ticked_total`/`settings`.
  - `clean_cmds`: `ScanOrigin`/`ScanEnd`/`OnScanEnd`/`run_on`/`start_scan`/`CleanEndOnDrop`.
  - `window::MAIN`/`is_open`/`open`, `toast::init`/`show`, `tray::ID`/`build`/`PauseItems`/`show_pause`/`show_total`/`refresh_total`, `schedule::start`/`scan_ended`/`rescan_now`.
  - Frontend: `api.cleanCancel()`, `events.onRescanRequested`, `Settings.autostart`/`reminderGb`.

## Opus review (2026-11-24, against `2d28928`) and how it was folded in

The reviewer (read-only, no build) checked the snippets against the code and the crate sources:
- tauri 2.12.7's tray, menu and `exit` → `ExitRequested` path;
- notification 2.8.1's `on_action`;
- single-instance 2.5.5's callback;
- the `windows` 0.62 registry, thread and priority signatures;
- rayon's `install`/`broadcast`, and the `OnScanEnd` fn-pointer coercion;
- that tauri-build accepts the `tray-icon` feature.

It found no critical issue. No background, tray or toast path reaches a clean or a delete; the quit/claim ordering and both drop orders hold; and removing the two close-banner UI tests is justified by the spec ("Scans and cleans … keep going when the window is closed"). Findings:

- **Medium: the spec's manual check "a scan started then window closed still finishes and toasts" wasn't built.** A page Rescan that ends with no window open now toasts its result like a tray Rescan (Decision 9, `scan_ended`, Task 11 Step 9).
- **Medium: a release exe run from `targetelease` would write the Run key.** `may_touch_registry` also refuses any exe in `…	arget\debug` or `…	argetelease` without the opt-in (Decision 11, Task 5 test).
- **Medium: a windowless start loaded all results just for the tooltip, and the idle target was loosened.** The tooltip at start comes from `lastTotal` in `schedule.json`, recounted after every scan and clean (Decisions 10, 17). Task 11 measures both idle cases against the spec's "a few MB".
- **Medium: the `ExitRequested` guard was untested inline code.** It is now `AppState::exit_allowed`, with a test (Task 6).
- **Low/medium: the "never cleans" guard test skipped the function the background path runs.** It now also checks `start_scan`'s text from `clean_cmds.rs`, and `autostart.rs` (Task 8).
- **Low: `window::open` could still build twice in a narrow race.** The build thread re-checks for the window first.
- **Low: the priority test assumed `cargo test` runs at normal priority.** The unmarked case now compares with this process's own class.
- **Low: the threshold field clamped on every keystroke and could send a fraction.** It is held as text and turned into whole GB (at least 1) on Save; tests cover `"0"`, `""` and `"2.5"`.
- **Low: `toHaveBeenCalledTimes(1)` was looser than the test it replaced.** Now `toHaveBeenCalledWith()`, listed in the safety conventions.
- **Low: Task 6's "no visible change" note was wrong.** Corrected: until Task 9, the close-banner button only stops the clean.
- **Low: `std::env::args()` panics on a non-Unicode argument.** Setup uses `args_os()` with `to_string_lossy`.
- **Low: git's priority can't be caught in Task Manager.** Task 11 polls `Win32_Process` instead.
- **Low: no test for tray Rescan while Settings is open.** Added.
- **Not confirmed locally:** whether the NSIS uninstaller removes the `Sweep` Run value. Recast relies on it (`RUN_VALUE` = `${PRODUCTNAME}`); the owner can check on an uninstall. A leftover value would only point at a missing exe.
