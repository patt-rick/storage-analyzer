# Sweep Step 5: Android Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The Clean tab also offers Android leftovers: each emulator (AVD), system images no AVD uses, and every build-tools version but the newest. None start ticked. AVDs are deleted with `avdmanager` when it is on `PATH`, otherwise by deleting the AVD folder and its `.ini`. System images and build-tools folders are deleted by Sweep, moved aside first.

**Architecture:** A new `sources/android.rs` implements the `Source` trait with a new `CandidateKind::Android`. Unlike Docker, its rows are folders: the scan walks and sizes them, and `after_measure` refuses unreadable folders and repositories, as caches do. Locations come from the environment exactly as the spec lists, each base checked with the caches' `usable_base` and network test. Pure helpers are unit-tested on temp trees: version ordering, `config.ini` reading, the lock check and AVD name rules. A fake `Tools` (avdmanager) and a fake `Processes` (Gradle daemon) cover the rest.

**Tech Stack:** Rust 1.96, Tauri 2.12.7; React 19, Vitest. CI as before.

**Spec:** `docs/superpowers/specs/2026-11-24-sweep-design.md`, "Android (`sources/android.rs`)", Defaults ("Never pre-ticked: … AVDs; system images; build-tools"), Testing ("Android: env-var resolution; unreadable AVD dir → no system-image candidates; locked AVD skipped"). Build step 5 of 7.

**Source of truth:** `feat/sweep-step4` at `fc8338b`. This plan is the first commit on `feat/sweep-step5`.

**Observed on the owner's machine (2026-11-25):**
- No `ANDROID_*` variables are set.
- The SDK is at `%LOCALAPPDATA%\Android\Sdk` (`build-tools\35.0.0` 139 MB, `build-tools\36.0.0` 138 MB, `platforms\android-36`, `ndk`, `cmake`, `cmdline-tools`).
- There is no `%USERPROFILE%\.android\avd` and no `system-images`.
- So the live check expects one row: `build-tools 35.0.0`, unticked, and no system-image or AVD rows.

---

## Decisions

1. **Locations (spec), each validated.**
   - AVD dir = `ANDROID_AVD_HOME`, else `%ANDROID_USER_HOME%\avd`, else `%USERPROFILE%\.android\avd`.
   - SDK = `ANDROID_HOME`, else `ANDROID_SDK_ROOT`, else `%LOCALAPPDATA%\Android\Sdk`.
   - A variable that is set but empty counts as unset.
   - The base taken must pass `usable_base` (local drive letter, absolute, no `.`/`..`, not a drive root), have no link on its path, and not resolve to a network path. If it fails, that area isn't looked in at all: no rows, and no fallback to the next variable.
   - The first variable that is set wins, as the Android tools do.
2. **Rows and ids.** Kind `android`, group "Android".
   - `android:avd:<name>`: path `<avd dir>\<name>.avd`, label `<name>` (emulator).
   - `android:system-image:<api>/<tag>/<abi>`: path `<sdk>\system-images\<api>\<tag>\<abi>`.
   - `android:build-tools:<version>`: path `<sdk>\build-tools\<version>`.
   - Names and versions must be plain (`[A-Za-z0-9._-]`, not starting with `-` or `.`), else the entry isn't offered.
3. **AVDs.**
   - Every `<name>.avd` folder directly in the AVD dir is a row. Its `<name>.ini` goes with it if present.
   - An AVD folder with any top-level entry named `*.lock` is refused: "Emulator may be running (lock files present); close it and rescan". Fail closed: a stale lock left by a crash also refuses.
   - An AVD folder Sweep can't list is refused: "Can't be read".
4. **Unused system images (spec, strict).**
   - Candidates only when the AVD dir exists, can be listed, and **every** `<name>.avd\config.ini` was read and parsed. Otherwise there are no system-image rows at all.
   - Missing AVD dir = not found = no system-image rows.
   - An image is in use if any AVD's `image.sysdir.1` or `image.sysdir.2` names it, compared after normalising (`/`→`\`, trailing `\` dropped, ASCII case-insensitive).
   - Image folders are the leaf folders exactly three levels down: `system-images\<api>\<tag>\<abi>`.
5. **Old build-tools (spec).**
   - Every version folder in `build-tools` except the newest.
   - Version order: dot-separated numbers, then a pre-release suffix (`-rc2`) sorting below the release.
   - A folder whose name isn't such a version is never offered and never counts as newest.
   - With 0 or 1 parseable versions, there are no rows.
6. **Never pre-ticked** (spec). The tick reasons:
   - AVD: "An emulator's data and settings".
   - System image: "Not used by any emulator; a project may still need it".
   - Build-tools: "Projects may pin this version (buildToolsVersion)".
7. **Same deep checks as caches.**
   - At scan, refused if any of these hold: a link on the path or the folder is itself a link ("Is a link or cloud folder"); on a network drive; under a user path or name exclusion ("Excluded by you").
   - After measuring, refused if part of it can't be read, or a `.git` is inside.
   - Links inside are allowed: Sweep deletes by hand with `remove_dir_all`, which never follows them. A tool is only used for AVDs (next point).
   - Build-tools rows are refused while a Gradle daemon runs (the caches' check, failing closed), because a build may be using them.
8. **Clean (one at a time, after project folders).** Everything is re-derived and re-checked right before deleting:
   - The location from the environment now. The row's path must equal it (ASCII case), else "Location changed since the scan".
   - `still_same_folder` against the scanned canonical path.
   - The scan-time checks (point 7), plus a fresh measurement and its refusal.
   - AVD: the lock check again.
   - System image: unused again, under point 4's strict rule.
   - Build-tools: still not the newest.

   Then:
   - **Dry run:** reports the fresh size and deletes nothing.
   - **AVD with `avdmanager` on `PATH`:** `avdmanager delete avd -n <name>`, 15-minute limit, run in the Windows folder. Inherited `ANDROID_*` variables are removed, then `ANDROID_AVD_HOME=<the scanned AVD dir>` is set, so it can only act in that folder. If it exits 0 but the folder is still there: Failed ("avdmanager left the AVD in place"). If it exits non-zero: Partial or Failed, as for caches, and nothing is deleted by hand (spec: a tool that runs and fails is not a reason to delete by hand).
   - **AVD without `avdmanager`:** delete the `.avd` folder moved aside (`delete_moved_aside`). Then remove `<name>.ini` if it is a plain file, not a link. A failure there shows as Partial ("the .ini couldn't be removed").
   - **System image, build-tools:** `delete_moved_aside`. An SDK component is never left half-deleted at its own path.
9. **Frontend.**
   - The kind `android` forms one group, "Android", in the kind view; in the project view its group is also "Android". Rows are named by their label.
   - Reveal and "Never sweep this" work, since these are real folders.
   - The confirm dialog lists Android items and adds one sentence: "Emulators are deleted with avdmanager when it is installed; system images and build-tools folders are deleted."
10. **Not in scope:** NDK, CMake, platforms, `cmdline-tools` versions, emulator snapshots inside an AVD. The spec doesn't list them.

---

## File map

| File | Change |
|---|---|
| `src-tauri/src/sources/android.rs` | create: env, locations, scanning helpers, `AndroidSource`, tests |
| `src-tauri/src/sources/mod.rs` | `pub mod android`, registered in `standard`, kind lists |
| `src-tauri/src/sources/caches.rs` | `pub(crate)` for `on_network`; `pub(crate) fn gradle_busy(&procs)` wrapping `busy_reason(Busy::Gradle, …)` |
| `src-tauri/src/model.rs` | `CandidateKind::Android` |
| `src-tauri/src/defaults.rs` | Android rows never tick (reason from `android::tick_decision`) |
| `src/api.ts`, `src/clean/grouping.ts`, `CandidateList.tsx`, `ConfirmDialog.tsx`, `testData.ts` + tests | `android` kind, group, dialog list and sentence |
| `README.md` | Android section |

## Tasks

- [ ] **Task 1: model + helpers.** Add `CandidateKind::Android` (serialises `"android"`, `has_folder` true), extend `one_source_per_kind`, and make `on_network` and `gradle_busy` available from caches. Tests: the kind serialises; `gradle_busy` matches the caches' existing Gradle behaviour.
- [ ] **Task 2: `android.rs` pure helpers, tests first.**
  - `AndroidEnv::from_vars(get)` with `avd_dir()` and `sdk_dir()` (Decision 1). Tests: precedence of each variable, empty = unset, unusable base → `None`, no fallback past an unusable set variable.
  - `parse_version` / version ordering (Decision 5). Tests: `36.0.0 > 35.0.0`, `34.0.0 > 34.0.0-rc3 > 34.0.0-rc1`, `30.0.10 > 30.0.9`, non-versions → `None`.
  - `plain_name`. Tests: plain names accepted; names starting with `-` or `.`, containing a space, `..` or a separator, and the empty name refused.
  - `sysdirs(config.ini text)`. Tests: `image.sysdir.1=system-images\android-34\google_apis\x86_64\` normalises; forward slashes; `.2`; keys with spaces around `=`; a missing key gives an empty list.
  - `has_lock(dir)`. Tests: a temp `.avd` with `hardware-qemu.ini.lock` (a file) or `multiinstance.lock` (a folder) is locked; none is not locked; unreadable is an error.
- [ ] **Task 3: `AndroidSource::detect` + tick.** Build rows per Decisions 2–7 on temp trees (`testutil::tmp`). Tests:
  - AVD rows, with and without `.ini`; a locked AVD refused.
  - System images: an unused one offered, a used one not. A missing AVD dir gives no system-image rows; so does an unreadable `config.ini` (a folder named `config.ini`) or a missing one.
  - Build-tools: all but the newest; a single version gives no row; a non-version folder ignored.
  - User exclusion refuses; a Gradle daemon refuses build-tools only; a link on the path refuses.
  - Never pre-ticked, with the reasons.
  - A cancelled scan finds nothing.
- [ ] **Task 4: clean.** Tests on temp trees:
  - Build-tools and system image deleted, moved aside first (folder gone, nothing left beside it).
  - AVD without avdmanager: folder and `.ini` gone. AVD with avdmanager: the fake records `delete avd -n <name>`, cwd = Windows folder, `ANDROID_` removed, `ANDROID_AVD_HOME` = the scanned dir. If the fake leaves the folder: Failed. If the fake exits 1: nothing deleted by hand.
  - Re-checks skip, deleting nothing: lock appeared, image now used, a newer build-tools no longer present so this one is newest, location env changed, folder swapped for a junction, Gradle daemon started.
  - Dry run deletes nothing and reports the size.
  - A refused row is never cleaned.
- [ ] **Task 5: register + pipeline.** `standard` gains `AndroidSource::standard(settings)`. Check that no test runs `detect` on `standard`. `defaults.rs` gets the tick hook. `cargo test`, clippy. Commit.
- [ ] **Task 6: frontend + README** (Decision 9). Tests: grouping (Android group in both views), CandidateList row named by label, ConfirmDialog lists Android items with the sentence (not in a dry run), and the context menu is still offered. `npm test`, `npm run build`. Commit.
- [ ] **Task 7: verification and review.**
  - Full checks plus `npx tauri build --debug --no-bundle`.
  - Live background scan (the step-4 method: back up `schedule.json`, backdate `lastScanAt`, start with `--background`). Expect exactly one Android row, `android:build-tools:35.0.0`, eligible, unticked, about 139 MB. Restore `schedule.json` afterwards.
  - Opus review of the finished work, folded in.
  - Update the memory progress note.

## Opus plan review (2026-11-25, against `f817ef7`) and how it was folded in

The review found 2 critical, 4 high and 4 medium problems, all in the AVD and system-image rules. The build follows these decisions instead of Decisions 3, 4, 5 and 8 above where they differ.

- **Critical: `avdmanager delete avd -n <name>` deletes whatever folder `<name>.ini`'s `path=` names**, even outside the AVD dir. **Also critical: the `.ini` name, not the folder name, is the AVD's name** (a rename keeps the old folder).
  - **Decision changed:** Sweep never runs `avdmanager`. It deletes the AVD itself, as the spec's own fallback ("else delete both"): the `.avd` folder moved aside, then every plain-file `.ini` in the AVD dir whose `path=`/`path.rel=` resolves to that folder.
  - This also removes the high finding (Java's file API follows junctions) and the medium one (`JAVA_OPTS` can redirect the tool).
- **AVDs are found from both sides.**
  - Every `<x>.avd` folder directly in the AVD dir that holds a `config.ini` is a row.
  - Its name is the stem of the one `.ini` pointing at it; with no `.ini`, it is an orphan named after the folder.
  - Two or more `.ini` files pointing at one folder: refused, "Several emulators point at this folder".
  - AVD folders outside the AVD dir are never offered.
- **High: the "unused system image" rule now counts every AVD.** That means every `.ini`'s target folder, wherever it is, plus orphan folders. Any `.ini` or `config.ini` that can't be read or parsed (including an `.ini` whose folder is missing) means no system-image rows.
  - `image.sysdir.1`/`.2` are resolved: relative to the SDK, absolute as is.
  - No `image.sysdir.*`: the image is derived from `target`/`tag.id`/`abi.type`. If those are missing or not plain names (e.g. an add-on target `Google Inc.:…`), there are no system-image rows.
- **High: other AVD homes.** No system-image rows while `ANDROID_PREFS_ROOT` or `ANDROID_SDK_HOME` is set: the tools may keep the AVDs that matter elsewhere.
- **Medium: running emulator.** A running `emulator.exe`, `emulator64-*` or `qemu-system-*` process refuses every AVD and system-image row. An unreadable process list counts as running.
- **Medium: image folders must look like images.** A system image is `system-images\<api>\<tag>\<abi>` holding `source.properties` or `package.xml`, with neither file at `<tag>` or `<api>`. The old two-level layout is never offered. An AVD folder must hold `config.ini`.
- **Medium: build-tools.** Kept: the newest stable release and every version newer than it, so a pre-release never costs the stable one. Two folders with the same version (`35.0`, `35.0.0`): neither offered.
- **Low: `ANDROID_HOME` and `ANDROID_SDK_ROOT` both set and different:** no SDK rows (current tools refuse this too).
- **Taken from "fine" notes:** a refused row gets an empty `canonical`, as for caches.
- **Not taken:** reporting a moved-aside leftover's path in Partial (`delete_moved_aside` already reports its own outcome, as for caches).

## Opus review of the finished work (2026-11-25) and how it was folded in

No critical finding. Deletes can only hit the shown folder and its own `.ini` files. Taken:
- **High: the unused-image rule compared paths as strings.** An image named another way (8.3 name, junction, other case, `.`/`..`, a leading `\`) looked unused. Now:
  - Images in use and image folders are compared by canonical path.
  - A path in use that can't be resolved makes the rule unsure (no image rows). One that doesn't exist can't be an image folder.
  - Sysdir values with `.`, `..`, or a root but no drive make the rule unsure.
  - Tested with an 8.3 absolute sysdir and an upper-case, forward-slash relative one.
- **Medium:**
  - `ANDROID_EMULATOR_HOME` set: no image rows.
  - Two emulators with one name (an orphan folder plus a renamed AVD): both refused.
  - `.ini` targets are matched by canonical path too, so "Several emulators point at this folder" can't be dodged by writing the path another way.
- **Low:**
  - A relative `path=` makes the rule unsure.
  - The `.ini` is removed once its folder has left its place, after a partial delete too, matched by the folder's canonical parent and name.
  - Added a test for an AVD and its image cleaned together.
- **Not taken (low):** `find()` runs again for each item cleaned. It only costs speed, and keeps the re-checks identical to the scan.

**Live check:** a background scan on the owner's machine gave exactly one Android row: `android:build-tools:35.0.0`, eligible, unticked, 145 MB. Docker showed "Docker not running".
