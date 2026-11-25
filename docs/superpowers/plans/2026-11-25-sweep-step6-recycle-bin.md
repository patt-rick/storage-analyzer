# Sweep Step 6: Recycle Bin Mode Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A setting, "Move to the Recycle Bin instead of deleting permanently" (off by default; the spec's default is permanent). When it is on, every folder Sweep deletes itself goes to the Recycle Bin, so the user can restore it. Covered: project folders; the Cargo and Gradle caches; a cache folder deleted because its tool is missing; Android emulators, images and build-tools. An item the Recycle Bin can't take (too big, or a drive with no bin) is **never** deleted permanently instead: it is reported as failed.

**Architecture:** `delete::recycle(path, before)` runs `IFileOperation` on a dedicated STA COM thread, with flags `FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOFX_EARLYFAILURE`. An `IFileOperationProgressSink` returns `E_ABORT` from `PreDeleteItem` whenever `TSF_DELETE_RECYCLE_IF_POSSIBLE` isn't in `dwFlags` (spec, Safety: "Recycle Bin mode"). Which outcome a run gives is a pure function of what the sink saw and whether the path is gone, so it is tested without COM. The sources that delete by hand learn a `recycle` flag from `sources::standard_with(settings, git, recycle)`. The clean command takes the confirmed mode as it takes `dry_run`, and the safer of "confirmed" and "settings" wins.

**Tech Stack:** Rust 1.96, `windows` 0.62 (adds `Win32_System_Com`, `Win32_UI_Shell`, `Win32_UI_Shell_Common`), Tauri 2.12.7; React 19, Vitest.

**Spec:** `docs/superpowers/specs/2026-11-24-sweep-design.md`, "Decisions taken" (Delete mode: permanent by default, Recycle Bin is a setting), Safety ("Recycle Bin mode: IFileOperation on a dedicated STA COM thread with an IFileOperationProgressSink. In PreDeleteItem, if TSF_DELETE_RECYCLE_IF_POSSIBLE isn't set, return E_ABORT and report the item as failed. It is never silently deleted permanently."), UI (Settings: delete mode), Testing ("Recycle Bin: too-large item aborted and reported failed (progress-sink path)"). Build step 6 of 7.

**Source of truth:** `feat/sweep-step5` at `0702f4b`.

---

## Decisions

1. **What goes to the bin.** Every folder (or Android `.ini` file) Sweep deletes itself. Tool cleans (npm, pnpm, Yarn, pip, dotnet) and Docker items can't go to the bin; they work as before. The confirm dialog says so in Recycle Bin mode: "Caches cleaned by their own tool, and Docker items, are removed for good." A tool clean is removing a re-downloadable cache, which is what the user ticked.
2. **No move-aside in Recycle Bin mode.** Caches and Android normally move a folder aside before deleting it, so a half-delete never leaves a broken folder at the tool's path. A recycle is a single move into the bin on the same volume (whole or not at all), and restoring it puts it back at its original path. So `recycle` acts on the original path directly.
3. **Never silently permanent.**
   - The sink aborts on any `PreDeleteItem` without `TSF_DELETE_RECYCLE_IF_POSSIBLE`.
   - Any aborted or failed run, or a path still there afterwards, is Failed. The reason is "Too big for the Recycle Bin, or this drive has none; nothing was deleted" when the sink aborted, otherwise the error's text.
   - A path gone after a run that reported an error is still Recycled. The move happened, since the sink never let a permanent delete through.
4. **A new outcome:** `CleanOutcome::Recycled { bytes }`, the size moved to the bin. It frees no disk space until the bin is emptied, and the summary says so ("Moved 3.2 GB to the Recycle Bin"). Stored results drop a recycled row like a freed one. History records `{"status":"recycled",…}`.
5. **Mode plumbing.**
   - `clean(scan_id, ids, dry_run, recycle)`: the UI sends the mode the user confirmed. The clean uses `recycle || settings.recycle`, because a mismatch can only make it safer, as for dry run.
   - Dry run still wins over everything: it deletes and recycles nothing.
   - `sources::standard_with(settings, git, recycle)` builds sources that recycle, and `standard` calls it with `false`.
   - `ProjectSource`, `CacheSource` and `AndroidSource` get a `recycle: bool` field (`with_recycle`). `DockerSource` ignores it.
6. **Re-checks are unchanged.** Every safety check still runs right before the action (`still_same_folder` and so on). The recycle replaces only the final delete call.
7. **Tests never fill the owner's Recycle Bin.**
   - The outcome logic (`recycle_outcome(sink_aborted, op_result, gone, before)`) and the sink's decision (`allow_delete(dwflags)`) are pure and unit-tested. That covers the spec's "too-large item aborted and reported failed".
   - One real end-to-end test is `#[ignore]`: it recycles a tiny temp folder. It is run by hand once in Task 6, and its entry removed from the bin afterwards.
8. **Settings.**
   - `Settings.recycle: bool`, default false, saved as `"recycle"`. Older settings files load with false.
   - The Settings panel gets a checkbox: "Move to the Recycle Bin instead of deleting permanently".
   - In the Clean tab, the toolbar shows "Recycle Bin mode: items can be restored" next to the dry-run note.
   - The confirm dialog says "will be moved to the Recycle Bin", and its button says "Move to Recycle Bin".

## Tasks

- [ ] **Task 1: `delete::recycle` + COM.**
  - Cargo features. `allow_delete(dwflags) -> bool`.
  - `recycle_outcome`, covering:
    - aborted → Failed with the too-big reason;
    - an error with the path still there → Failed with the error;
    - an error with the path gone → Recycled;
    - success with the path still there → Failed ("still there after the move");
    - success with the path gone → Recycled.
  - `recycle(path, before)`: a thread with `CoInitializeEx(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)`, then `CoCreateInstance(FileOperation)`, flags, `SHCreateItemFromParsingName`, `Advise(sink)`, `DeleteItem`, `PerformOperations`, `GetAnyOperationsAborted`, `Unadvise` and `CoUninitialize`. A panic or join error → Failed.
  - The `#[ignore]` end-to-end test.
- [ ] **Task 2: model, settings.**
  - `CleanOutcome::Recycled`, serialised `"recycled"`.
  - `Settings.recycle` and its tests (default false; old files load with false).
  - `clean_cmds` drops recycled rows like freed ones.
- [ ] **Task 3: sources.**
  - The `recycle` field and `with_recycle` on the three sources, and `standard_with`.
  - Each hand delete calls `delete::recycle` when the flag is set:
    - `project.rs` (`delete_counted`);
    - `caches.rs`, both `delete_moved_aside` calls;
    - `android.rs`, the folder and then each `.ini`.
  - Tests: with the flag set, each source's hand-delete path calls the recycler, not the permanent delete, and its re-checks still run. To make that testable, the sources call a `Deleter` seam (`fn(&Path, u64, bool) -> CleanOutcome`) that tests swap for a recorder, and real code passes `delete::act`.
- [ ] **Task 4: the clean command.**
  - The `recycle` parameter; `recycle || settings.recycle`; `sources_now` builds with `standard_with`.
  - Test: the effective mode is the safer of the two (pure helper `effective_mode`).
- [ ] **Task 5: frontend.**
  - `api.ts`: `clean(..., recycle)`, `Settings.recycle`, the `recycled` outcome.
  - `CleanView`: `Confirming.recycle` taken from settings; `freedOf` counts recycled; `cleanSummary` says "Moved … to the Recycle Bin" (a mix: "Freed X, moved Y to the Recycle Bin"); `problems` excludes recycled.
  - `ConfirmDialog`: Recycle Bin wording and the tool/Docker sentence.
  - `SettingsPanel`: the checkbox.
  - Tests for each, plus fixtures gaining `recycle: false`.
- [ ] **Task 6: README, verification, review.**
  - README: a "Delete mode" section.
  - Full checks plus `npx tauri build --debug --no-bundle`.
  - Run the ignored end-to-end test once (`cargo test -j 2 -- --ignored recycle_end_to_end`). Then check that the folder is in the Recycle Bin, and remove that entry.
  - Opus review of the finished work, folded in.
  - Update the progress memory.

## Opus plan review (2026-11-25) and how it was folded in

- **Critical: "Recycled" must come from Windows, not from "the path is gone".** The sink records every `PostDeleteItem`. Recycled requires at least one, each succeeded with a non-null new item in the bin, and no abort from the sink or the shell. Gone without that confirmation is Failed ("Removed, but Windows didn't confirm it is in the Recycle Bin").
- **High: caches and Android keep move-aside.** The folder is renamed aside first, then the moved copy is recycled, so a tool's path is never left half-recycled. This supersedes Decision 2. A partial recycle is reported.
- **High: the Android `.ini` is recycled too.** Leftovers are reported.
- **Medium/low:**
  - Flags: `FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_NO_UI | FOFX_EARLYFAILURE`, never `FOF_WANTNUKEWARNING`.
  - The COM sink is tested through its interface: `PreDeleteItem(0)` gives `E_ABORT`, `128` is allowed, and a `PostDeleteItem` without a new item is unconfirmed.
  - Tests use a `cfg(test)` fake bin, so they never reach the real one.
  - README and settings text say that a full bin makes Windows drop its oldest items.
  - The `windows-core` dependency is needed by `#[implement]`.

## Opus review of the finished work (2026-11-25) and how it was folded in

No path deletes permanently in Recycle Bin mode (every hand-delete call site checked). Taken:
- **High: a refused cache or emulator was left renamed aside.** That broke the tool's cache or the emulator, while the message said "nothing was deleted". Now a moved-aside copy the bin refused, still whole, is renamed back to its place. The Android `.ini` is removed only when the folder really went. Tested.
- **Medium: space in the bin was reported as freed.** There is a new outcome, `PartlyRecycled { bytes, reason }`, counted under "moved to the Recycle Bin", never as freed. It is used for a partial recycle and for an emulator whose `.ini` couldn't be moved.
- **Medium: the dialog promised a plain restore.** It now says caches and Android items come back under a `…sweep-deleting-…` name to rename back. The README says the same.
- **Low:**
  - The path goes to the shell losslessly (`encode_wide`).
  - The tool-fallback sentence says "moved to the Recycle Bin" in this mode.
- **Not taken (low):** a real-bin test of a refused item (it needs a drive without a bin). The sink's refusal is tested at the COM interface instead.

**Live check:** the ignored end-to-end test ran once against the real Recycle Bin. Windows confirmed the item (`PostDeleteItem` gave its new item), and a junction's target inside it was untouched. The test entry was then removed from the bin.
