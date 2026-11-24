# Sweep Step 2: Global Caches Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add the second junk source: the global caches of npm, pnpm, Yarn, Cargo, Gradle, pip and NuGet. Each is found at its fixed location, sized, shown in the Clean tab under "Global caches" and cleaned with the tool's own command where the spec says so. This step also introduces the `Source` trait that every later source (Docker, Android) plugs into.

**Architecture:** `sources/mod.rs` gains `trait Source` (detect, after-measure refusal and re-tick, user-exclusion check, re-check-and-clean). The step-1 project logic moves behind it unchanged as `ProjectSource`. The new `CacheSource` (`sources/caches.rs`) holds a table of exact cache locations derived from `%LOCALAPPDATA%` / `%USERPROFILE%`. `sweep.rs` and `clean.rs` become generic over sources; `clean.rs` keeps step 1's stop flag, per-item settings re-read and one `GitCache` per clean. Tool commands go through `proc.rs` (new `.cmd` shim lookup, prefix-based environment clearing like `git.rs`, and a `Tools` trait so tests use a fake). Running-process checks for Cargo/Gradle go through the new `running.rs` (sysinfo, behind a `Processes` trait). The frontend learns the `cache` kind.

**Tech Stack:** Rust 1.96, Tauri 2, rayon, sysinfo 0.32 (already a dependency, 0.32.1 in `Cargo.lock`), `windows` 0.62; React 19, Vitest. CI (`.github/workflows/ci.yml`) runs `npm test`, `npm run build`, `cargo test`, `cargo clippy --all-targets -- -D warnings` and `npx tauri build --debug --no-bundle`.

**Spec:** `docs/superpowers/specs/2026-11-24-sweep-design.md`, sections "Global caches (`sources/caches.rs`)", Safety, Defaults, Data flow, Clean flow, Testing. This is build step 2 of 7.

**Source of truth:** the code on `feat/sweep-step2`, which starts at the finished step 1 (`f6552c5`). Every snippet below was checked against that commit. Step 1 gained a lot after its plan was written (stop flag and `clean_cancel(close)`, `clean-done`, `scan_status` and UI reattach, `CleanResponse { results, notes }`, `HistoryLog`, nested-candidate drop, the unborn-HEAD tick reason, git hardening in `git.rs`); the tasks below keep all of it. If the compiler disagrees with a snippet, follow the code and keep the behaviour and tests.

**Owner rule (from `~/.claude/CLAUDE.md`):** an Opus subagent reviewed this plan adversarially (2026-11-24, against `f6552c5`) and its findings are folded in. Another Opus review of the finished work happens before it is reported done (Task 11, Step 10). Lint-only fixes get no review: verify with clippy and move on.

---

## Decisions (spec gaps and ambiguities, each settled on the safe side)

1. **Only the fixed locations in the spec table are used.** Tool overrides (`CARGO_HOME`, `GRADLE_USER_HOME`, `NUGET_PACKAGES`, `npm_config_cache`, `PIP_CACHE_DIR`, `YARN_CACHE_FOLDER`, pnpm `store-dir`) are not followed: an override pointing somewhere broad (a profile, a drive) must never become a deletable "cache". The base variable must be a plain local drive path: a drive-letter prefix (`C:\…`, not UNC `\\host\share`, `\\?\…` or `\\.\…`; step 1's git pre-check refuses network paths for the same reason), absolute, no `.`/`..`, and not a drive root. If it isn't, that cache is not looked for. A drive letter mapped to a share (a redirected profile) passes that test, so `assess` also refuses a location whose resolved path (`try_norm`) is `\\host\share\…` ("On a network drive"), at scan and at clean.
2. **Tools are pinned to the folder shown.** Each tool command gets the shown path through its own flag or variable (`npm --cache`, `pnpm --store-dir`, `yarn --cache-folder`, `pip --cache-dir`, `NUGET_PACKAGES` for `dotnet`), so a user's config can't make it clean a different folder from the one confirmed. Where it runs from, and what it inherits, is Decision 19.
3. **"Tool not found"** means not found on `PATH` as `<name>.exe`, `.cmd` or `.bat` (only absolute `PATH` entries are searched, never one inside a `node_modules` or virtualenv folder: `npm run tauri dev` and an activated venv put repository folders first on `PATH`), or the spawn reports not-found **and** the program file is really gone. A lookup error other than not-found counts as installed (the run then fails). Only a real not-found is the folder deleted by hand. A non-zero exit, a timeout (15 min) or any other error reports **Failed** and nothing is deleted by hand (spec).
4. **pnpm is never deleted by hand.** The spec's pnpm row ("never delete the store wholesale") beats the general fallback. If pnpm isn't installed, the row is shown as not eligible with that reason.
5. **The pnpm store is never pre-ticked** (spec says caches > 1 GB are). `pnpm store prune` frees only packages no project uses, so the store's size overstates what the clean frees. Pre-ticking it would also inflate the step-3 reminder total.
6. **Cargo becomes three rows** (`registry\cache`, `registry\src`, `git\checkouts`), each with its own id, size and tick. Only those subfolders are ever deleted (spec).
7. **Busy checks** (Gradle daemon, `cargo`/`rustc`) run at scan time, where they mark the row not eligible with the reason (rescan after closing the tool), and again right before cleaning, where they skip the row. Fail closed: if the process list can't be read, every Cargo and Gradle row counts as busy, and a `java.exe` whose command line can't be read counts as a Gradle daemon. Cargo-named processes are `cargo.exe`, `rustc.exe` and `cargo-*.exe`. Sweep's own parent processes are **not** exempt: under `npm run tauri dev`, `cargo` is Sweep's parent, so Cargo rows show "Cargo or rustc is running" in dev (checked in Task 11 with a release build).
8. **"> 1 GB" means more than 1 GiB** (`1 << 30` bytes), which is what the UI's `humanSize` shows as "1.0 GB".
9. **Exclusions apply to caches, protected areas don't.** Caches live in areas the project walker treats as protected (`AppData`, dot-folders). A cache is allowed there **only at its exact table location**, recomputed from the environment at clean time. Project protection is unchanged: `CacheSource` never uses `SkipSet::standard`, and `ProjectSource` never sees cache paths. The user's path exclusions (prefix) and name exclusions (any component) do apply to caches, so "Never sweep this" works on a cache row.
10. **Same deep checks as project folders.** A cache with an unreadable subfolder, or a `.git` anywhere inside, is not eligible at scan time and is skipped at clean time. The one exception is **Cargo git checkouts**: Cargo's own clones live there and Cargo recreates them from `git\db`.
11. **Clean order:** project folders first (up to 4 at once, as in step 1), then caches one at a time. Deleting a pnpm project's `node_modules` before the store is pruned lets the prune free more. The spec runs tool commands sequentially; Cargo/Gradle deletes join that sequence for simplicity.
12. **Sizing order:** project folders first, then caches, sharing one hard-link set. A store file hard-linked into a scanned project counts toward the project, so the pnpm store row shows roughly what pruning frees.
13. **Freed for a tool clean** is the fresh size before the tool ran minus a re-measure after (never below 0; if the after-measure fails, 0 is claimed). If the tool exits non-zero or times out but part of the cache went, the row reports **Partial** with those bytes; otherwise Failed. A dry run reports the fresh size and runs nothing. **Amended:** a spec may name the subfolder its tool empties (npm: `_cacache`; `npm cache clean` leaves `_npx`). When the tool will run, the row's size, its pre-tick and a dry run's figure come from that subfolder (missing: 0); the safety checks and the freed figure still use the whole folder.
14. **Ids:** a cache's id is `cache:<key>` (stable across scans, can't collide with a project path). Its `path` is the folder. History lines record the path (`history_path`), written per item by step 1's `HistoryLog`; a failed write is returned once as a note in `CleanResponse.notes`, for cache items as for folders. Every scan also drops a second report of the same canonical folder under another id, so no folder is listed or cleaned twice.
15. **A missing cache is not a candidate.** Anything else odd at the location (a file instead of a folder, a link, an access error) is shown as a refused row instead of being hidden.
16. **Yarn means Yarn 1** (`Yarn\Cache`). Berry's cache is not in the spec table. If `yarn` turns out to be Berry and fails outside a project, the row reports Failed and nothing is deleted. **Amended after hands-on testing:** Berry (Yarn 4 via Volta) rejects `--no-default-rc`, so every real clean failed. When a `yarn` is found, Sweep now asks it `yarn --no-default-rc --version` (Decision 19's hygiene, Windows folder, 10 s limit) at scan and again right before the clean, with the program that will run. Only major version 1 may clean; any other answer, error, "not found" or timeout makes the row not eligible with a plain reason, and nothing is deleted by hand. A yarn not found by the lookup still falls back to the hand delete.
17. **Trait shape differs from the spec sketch:** `kind()` doubles as the id. `detect` reports through a callback (as step 1's `ScanSink` does), not a channel. The trait adds `after_measure` (refusal after sizing, and a re-tick for sources whose tick depends on the size) and `excluded_now`, and `clean(c, dry_run)` returns the step-1 `CleanOutcome`. Which kinds clean in parallel is a fixed rule (`sources::cleans_in_parallel`: project folders only), not a trait method, because the clean pipeline decides the order before it has any item's sources.
19. **Tools never take orders from scanned content or repository config.** No tool runs during a scan, except the Yarn version check of Decision 16, which runs with the clean's full hygiene below; otherwise detection is a `PATH` lookup and filesystem reads only. At clean time, the same hygiene step 1 gives git (`git.rs`: fixed cwd, inherited `GIT_*` removed by prefix, not by list):
    - the program is the resolved absolute path from `PATH` (absolute entries only). A `.cmd`/`.bat` shim runs through std's batch handling (Rust ≥ 1.77: `cmd.exe /e:ON /v:OFF /d /c` with escaped arguments; `/d` skips the registry `AutoRun` command), which refuses arguments it can't escape;
    - it runs with `NoDefaultCurrentDirectoryInExePath=1`, so a `.cmd` shim's own `node` lookup can't pick a program from the working folder;
    - its working folder is **the Windows folder**, taken from the OS (`GetSystemWindowsDirectoryW`), never from the user-settable `SystemRoot` variable, and not anything under the profile. npm, pnpm, corepack, Yarn and dotnet walk up from the working folder looking for `package.json`, `.npmrc`, `.yarnrc`, `pnpm-workspace.yaml`, `global.json` or `NuGet.Config`, and everything under `%USERPROFILE%` is scan-root content (the owner's home is itself a git repo). The Windows folder and the drive root above it are admin-owned. If it can't be found, isn't a plain local drive path (Decision 1's rule) or resolves to a network path, the row is skipped;
    - every inherited variable in the tool's families is removed **by prefix** (ASCII case-insensitive, as Windows compares names), so a variable nobody listed can't inject code or swap config: Node tools (npm, pnpm, Yarn and a corepack shim) lose `NODE_*`, `npm_config_*`, `PNPM_*`, `YARN_*`, `COREPACK_*`; pip loses `PIP_*` and `PYTHON*`; dotnet loses `DOTNET_*`, `COMPlus_*` (the runtime reads it as an alias of `DOTNET_*`), `CORECLR_*` (`CORECLR_PROFILER_PATH` loads a native DLL), `COREHOST_*`, `NUGET_*`, `MSBUILD*`. A matching variable whose name isn't valid Unicode can't be removed by name: the tool doesn't run and the row reports Failed (as `git.rs` refuses);
    - then Sweep sets only what it needs: the location pin (Decision 2), `npm_config_update_notifier=false` for npm, `COREPACK_ENABLE_NETWORK=0` for Node tools (a corepack shim never downloads a package manager mid-clean; without a cached one it fails, nothing is deleted), `DOTNET_NOLOGO=1` and `DOTNET_CLI_TELEMETRY_OPTOUT=1` for dotnet;
    - per-user rc files at the profile root are switched off, because the profile is a git working tree on the owner's machine: npm and pnpm get `npm_config_userconfig=<Windows folder>\sweep-no-user-config` (a file that doesn't exist, in a folder only admins can write; if it exists, the row is skipped); Yarn runs with `--no-default-rc` (Yarn 1 would otherwise run a `yarn-path` named in `~\.yarnrc`); pip runs with `--isolated` (ignores environment variables and per-user config).

    Config inside tool areas still applies: npm's and pnpm's global config, pnpm's `%LOCALAPPDATA%\pnpm\config\rc`, and `%APPDATA%\NuGet\NuGet.Config` (NuGet config names folders and feeds, never a command, and `NUGET_PACKAGES` overrides its `globalPackagesFolder`). The location pin overrides any cache location in them. None of these cache commands needs the network.
20. **Exclusions are re-read for each item.** Step 1 already does this (`run_clean_live` with `skip_now`) and shares one `GitCache` across a clean (`run_each`). Task 3 keeps both with sources: `run_clean` takes a `sources_now` function, called right before each item with the clean's one `Arc<GitCache>`, that loads the settings and builds the sources from them. A "Never sweep this" added mid-clean applies to every item not yet started. If the settings can't be read, that item is skipped ("Couldn't read settings, try again") and is never cleaned with defaults.
21. **Carried over from step 1, unchanged:** a broken or unreadable inner `.git` never lets an outer repo decide eligibility; git runs with `SAFE_CONFIG` (`core.fsmonitor=`, `core.useBuiltinFSMonitor=false`, `safe.bareRepository=explicit`), `ENV` (`GIT_OPTIONAL_LOCKS=0`, `GIT_TERMINAL_PROMPT=0`, `GIT_ALLOW_PROTOCOL=none`, `GIT_NO_LAZY_FETCH=1`), every inherited `GIT_*` removed, filter drivers emptied, `preflight` refusing network/`%(`/include/link/alternates/bare-looking repos, `diff-index` + `ls-files --others` for the badge, `cat-file` for the last commit, and no `git status`. All of it lives in `git.rs`/`safety.rs`, which Task 3 calls without changing. Caches never run git.
25. **Stop and close cover caches.** Step 1's stop flag (`clean_cancel`, "Stopped by you") is checked before every item, project folder or cache, in both phases. A tool already running is not killed: it finishes or hits its 15-minute timeout, so "Stop after current items" can wait that long. The close guard (`AppState::blocks_close` → `close-blocked`) holds for the whole clean, cache phase included, because `Busy::Cleaning` is held until the clean task ends. "Stop after current items and close" closes once the cache in progress finishes. `scan_status` and the UI's reattach are kind-agnostic: a page reloaded mid-clean shows `Cleaning n/m` counting caches too; a page reloaded mid-scan gets cache rows at the `scan-done` reload if their `candidate-found` went out before it listened (caches are detected first, in well under a second).
26. **No candidate inside another, of any kind.** Step 1 drops a project candidate that lies inside another (overlapping roots). Task 3 keeps that check on paths and adds the same check on canonical folders across all kinds, so a cache row and a project row can never overlap, whatever the environment says. A candidate with no canonical path is judged on its path only (its clean is refused anyway: `still_same_folder` needs a canonical path). A cache row refused at detect time gets **no** canonical path: it may be a link, whose canonical path is the link's target, and it must never hide a real row elsewhere through either check.
22. **A link inside a tool-cleaned cache refuses the row.** Sweep's own deletes never follow links (`remove_dir_all`), but a tool may: `pip cache purge` walks with `os.walk`, which can follow junctions, and developers junction NuGet package folders to local builds. `size_of` now counts the reparse points it meets (`Measured::links`). Any link inside a cache that a tool cleans makes the row not eligible at scan time and skipped at clean time ("Contains a link; Sweep won't let a tool clean it"). The folders Sweep deletes itself (Cargo, Gradle) may contain links: they are removed as links. **Amended:** pnpm 10 keeps a junction per project at `<store>\v<digits>\projects\<entry>`, so every pnpm 10 store was refused. For the pnpm store only, links exactly there (junction or symlink to a folder, under real folders) are allowed: pnpm reads them to know what is in use and prune doesn't delete through them. One walk (`size::stray_links`) judges every link where it sits; any other link still refuses.

    **Accepted window (recorded, not closed):** a tool resolves the cache path by name for its whole run (up to 15 minutes), while Sweep's own deletes keep step 1's microsecond window. Swapping the folder or an ancestor for a junction in that time needs write access to the user's own profile, i.e. code already running as the user, which could delete anything itself. Holding a handle on the folder during the run was considered and rejected: without delete sharing it can stop the tool removing what it should, and it doesn't reliably pin ancestors. Instead `run_tool` re-runs `still_same_folder` after the tool exits and reports **Failed** ("Moved or replaced since the scan while npm ran; check <path>") if the folder was swapped; a folder the tool removed itself is fine.
23. **Sweep's own cache deletes move the folder aside first.** Cargo marks an extracted crate complete with `.cargo-ok`, and Gradle trusts its `modules-2` layout. A delete that stopped part-way on a locked file would leave a cache the tool trusts but that is broken. `delete::delete_moved_aside` therefore works in three steps:
    - It renames the folder to a sibling `<name>.sweep-deleting-<pid>-<n>` in one step. If that fails, the row is Skipped ("In use…") and nothing is touched.
    - It checks the moved entry is not a link. If it is, it renames it back and skips.
    - It deletes the moved copy.

    A partial delete leaves only the moved-aside copy, which the reason names; the tool's path is simply missing and the tool recreates it. **Known limitation:** a later scan doesn't list leftover `*.sweep-deleting-*` folders; the Partial/Failed reason (and so the history line) names the folder for the user to remove. Listing them is a follow-up, not v1. The not-installed fallbacks (npm, Yarn, pip, NuGet) use the same path. Project folders keep step 1's direct delete.
24. **Known limitation (fail closed):** two caches stay refused with "Contains a git repository": a Gradle cache with source-dependency clones (`caches\vcs-1`), and an npm cache holding a leftover failed git install (`_cacache\tmp\git-clone*`). The user can run the tool themselves. Path-specific exceptions aren't worth it in v1.
18. **Caches have no git badge.** `GitBadge` gains `NotApplicable` (`"notApplicable"`), which the UI renders as nothing. Caches have no "last touched" (`null`).

---

## The caches (exact locations, detection, cleaning)

`L` = `%LOCALAPPDATA%`, `U` = `%USERPROFILE%`. A row exists only if the folder exists.

| key (id `cache:<key>`) | Label | Location | Clean | Fallback if tool missing | Busy check | Pre-tick |
|---|---|---|---|---|---|---|
| `npm` | npm cache | `L\npm-cache` | `npm cache clean --force --cache <path>` (+ `npm_config_update_notifier=false`; npm, pnpm and yarn all run with every `NODE_*`, `npm_config_*`, `PNPM_*`, `YARN_*`, `COREPACK_*` removed and `COREPACK_ENABLE_NETWORK=0`; npm and pnpm also get `npm_config_userconfig` pointed at a missing file) | delete folder | – | > 1 GiB |
| `pnpm` | pnpm store | `L\pnpm\store` | `pnpm store prune --store-dir <path>` | **none**: row not eligible | – | never |
| `yarn` | Yarn cache | `L\Yarn\Cache` | `yarn --no-default-rc cache clean --cache-folder <path>` | delete folder | – | > 1 GiB |
| `cargo-registry-cache` | Cargo registry cache | `U\.cargo\registry\cache` | move aside, then delete | – | cargo/rustc | > 1 GiB |
| `cargo-registry-src` | Cargo registry sources | `U\.cargo\registry\src` | move aside, then delete | – | cargo/rustc | > 1 GiB |
| `cargo-git-checkouts` | Cargo git checkouts | `U\.cargo\git\checkouts` | move aside, then delete (`.git` inside allowed) | – | cargo/rustc | > 1 GiB |
| `gradle` | Gradle caches | `U\.gradle\caches` | move aside, then delete | – | Gradle daemon | > 1 GiB |
| `pip` | pip cache | `L\pip\Cache` | `pip --isolated cache purge --cache-dir <path>` (every `PIP_*`, `PYTHON*` removed) | delete folder | – | > 1 GiB |
| `nuget` | NuGet packages | `U\.nuget\packages` | `dotnet nuget locals global-packages --clear` with `NUGET_PACKAGES=<path>` (+ `DOTNET_NOLOGO=1`, `DOTNET_CLI_TELEMETRY_OPTOUT=1`; every `DOTNET_*`, `COMPlus_*`, `CORECLR_*`, `COREHOST_*`, `NUGET_*`, `MSBUILD*` removed first) | delete folder | – | > 1 GiB |

**Eligible at scan time** only if all hold (`CacheSource::assess`): the path is the table location (on a plain local drive path, Decision 1); it is a folder, not itself a link, and has no link on any ancestor; its normalized path isn't under a user path exclusion and has no component matching a name exclusion; its busy check passes; and if the tool has no fallback, the tool is installed. After sizing: no unreadable subfolder, no `.git` inside unless allowed, and no link inside if a tool cleans it. Every tool runs from the Windows folder (from the OS) with `NoDefaultCurrentDirectoryInExePath=1` and its variable families cleared (Decision 19). Fallback deletes also move the folder aside first.

**Before cleaning** (`CacheSource::clean`, in order): the clean wasn't stopped (checked generically in `run_clean`, Decision 25); the row was eligible at scan time (checked generically in `run_clean`); its id maps to a known cache; the location recomputed from the environment *now* equals the stored path; the folder still exists, isn't a link, has the same canonical path and no link on the path (`safety::still_same_folder`); `assess` passes again; a fresh measure shows nothing unreadable and no disallowed `.git`; then `still_same_folder` once more right before acting.

---

## File map

Rust (`src-tauri/src/`):

| File | Status | Responsibility |
|---|---|---|
| `model.rs` | modify | `CandidateKind::Cache`; first `tests` module |
| `git.rs` | modify | `GitBadge::NotApplicable` (nothing else in `git.rs` changes) |
| `safety.rs` | modify | `still_same_folder` (moved from `clean.rs`, takes the canonical string) |
| `size.rs` | modify | `measure_alone` (replaces `clean.rs`'s private `measure`); `Measured::links` (reparse points met) |
| `delete.rs` | modify | `delete_counted`: delete and report Freed/Partial/Failed (moved from `clean.rs`'s `clean_one`); `delete_moved_aside` for caches |
| `defaults.rs` | modify | `apply_tick` (replaces `sweep.rs`'s private `set_tick`); cache tick rule delegated to `caches` |
| `sources/mod.rs` | rewrite (2 lines today) | `Source` trait, `ScanCtx`, `Sources`, `SourcesNow`, `source_for`, `cleans_in_parallel`, `standard()`, test-only `FakeSource` and `projects_only` |
| `sources/project.rs` | modify | `SkipSet::user_only`; `ProjectSource` (holds `build_candidate` and `PNPM_NOTE` from `sweep.rs`, with the unborn-HEAD tick reason, and the clean steps from `clean.rs`'s `clean_one`) |
| `sources/caches.rs` | create | Cache table, `CacheEnv`, locations, busy rules, tick rule, `CacheSource` |
| `proc.rs` | modify | `which`/`which_in` (`.exe`/`.cmd`/`.bat` on `PATH`, project folders skipped, lookup errors count as present), `names_with_prefixes`, `Tools` trait, `SystemTools`, `TOOL_TIMEOUT` |
| `running.rs` | create | `ProcInfo`, `Processes` trait, `SystemProcesses` (sysinfo) |
| `sweep.rs` | modify | Generic scan: all sources detect in parallel, first-report-wins by id and canonical folder, nested candidates of any kind dropped, projects sized first |
| `clean.rs` | modify | Generic `run_clean` (replaces `run_clean_live`, the test-only `run_clean` and `run_each`): stop flag per item, ineligible refused, sources rebuilt from fresh settings per item with one shared `GitCache`, dispatch by kind, project folders in parallel first, then the rest in order. `STOPPED` stays |
| `clean_cmds.rs` | modify | `sources_now` replaces `skip_now`; `results()` asks each source `excluded_now`; `HistoryLog::record` takes the path (`history_path`) |
| `lib.rs` | modify | `mod running;` |
| `platform/win.rs` | modify | `windows_dir()` (`GetSystemWindowsDirectoryW`) |
| `Cargo.toml` | modify | `windows` feature `Win32_System_SystemInformation` |

Frontend (`src/`): `api.ts` (kind and badge types), `clean/grouping.ts` (caches group, `noun`), `clean/CandidateList.tsx` (cache row naming), `clean/SummaryBar.tsx`, `clean/ConfirmDialog.tsx`, `clean/CleanView.tsx` (nouns, cache sentence, problem titles), `clean/testData.ts` (`cacheCand`), tests beside them. `useScan.ts` needs no change. `README.md`.

**Conventions for every task:** run Rust commands from `src-tauri/`, frontend commands from the repo root. Test temp folders come from `testutil::tmp()` (rooted at `%SystemDrive%\sweep-test-tmp`; never use `tempfile::tempdir()` for anything a safety check judges). Tests never change process environment variables for cache locations: they pass a `CacheEnv` instead (the one env-changing test, in `proc.rs`, uses `testutil::with_env` on a variable of its own). If the compiler reports a renamed API item (sysinfo, `windows`), fix the name, not the behaviour, and keep the tests unchanged.

**Every Rust task ends green under CI's rules:** before each commit run `cargo test` **and** `cargo clippy --all-targets -- -D warnings`. Items added before Task 8 wires them in are used only by tests, so the non-test build reports them as dead code: put `#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8` on exactly the items the compiler names (or on the `mod` declaration for `caches`). Task 8 removes every such line (`grep -rn "used from Task 8" src` prints nothing) and clippy must still pass. Never silence any other lint.

**Safety conventions (lessons from step 1's reviews; every task follows them):**
- Every error means not eligible at scan time, or skipped/failed at clean time; never a delete. When in doubt, refuse.
- Right before acting, re-check: the folder still exists, isn't a link, has the same canonical path and no link on its path, and a fresh measure finds no unreadable subfolder and no `.git` (except where Decision 10 allows it).
- Never follow reparse points. Normalize paths (`try_norm`) before any exclusion or protection check. Never build on a network path (Decision 1).
- No external program runs during a scan for caches. A tool runs only at clean time, from its resolved absolute path, in the Windows folder (from the OS), with profile-root rc files off, with every inherited variable of its families removed by prefix and nothing inside the cache that is a link (Decisions 19, 22). Git keeps all of step 1's hardening (Decision 21).
- Exclusions are re-read for each item cleaned (Decision 20); settings that can't be read never fall back to defaults. The stop flag is checked before every item (Decision 25).
- Ids are stable and de-duplicated; no candidate lies inside another (Decision 26). The UI sends only eligible, ticked ids, and keeps the user's mid-scan tick changes.

---

### Task 0: Branch

The branch already exists (created from the finished step 1 at `f6552c5`; this plan is its first commit).

- [ ] **Step 1: Check the branch**

```bash
cd "C:/Users/Patrick Ackom/Desktop/repos/sweep"
git rev-parse --abbrev-ref HEAD
git merge-base --is-ancestor f6552c5 HEAD && echo "has step 1"
git status --short
```

Expected: `feat/sweep-step2`, then `has step 1`, then no output (clean tree). If the branch is missing or another branch is checked out, stop and ask; don't create or switch branches.

- [ ] **Step 2: Baseline is green**

```bash
npm test
cd src-tauri && cargo test && cargo clippy --all-targets -- -D warnings && cd ..
```

Expected: all pass, no clippy warnings.

---

### Task 1: Cache kind and "no badge" in the model

**Files:** Modify `src-tauri/src/model.rs`, `src-tauri/src/git.rs`.

- [ ] **Step 1: Write the failing tests** (append to `src-tauri/src/model.rs`; it has no `tests` module yet)

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_badges_serialize_for_the_ui() {
        assert_eq!(serde_json::to_string(&CandidateKind::Cache).unwrap(), "\"cache\"");
        assert_eq!(serde_json::to_string(&CandidateKind::ProjectFolder).unwrap(), "\"projectFolder\"");
        assert_eq!(serde_json::to_string(&GitBadge::NotApplicable).unwrap(), "\"notApplicable\"");
    }

    #[test]
    fn a_step1_scan_file_still_loads() {
        let json = r#"{"scanId":"s","startedAt":1,"finishedAt":2,"candidates":[{"id":"C:\\p\\node_modules","kind":"projectFolder","path":"C:\\p\\node_modules","folder":"node_modules","project":"C:\\p","size":10,"badge":"clean","lastTouched":1,"eligible":true,"reason":null,"note":null,"preTicked":true,"tickReason":null,"canonical":"C:\\p\\node_modules"}],"skippedDirs":0,"cancelled":false}"#;
        let r: ScanResult = serde_json::from_str(json).unwrap();
        assert_eq!(r.candidates[0].kind, CandidateKind::ProjectFolder);
        assert_eq!(r.candidates[0].badge, GitBadge::Clean);
    }
}
```

- [ ] **Step 2: Run to see it fail**

Run: `cargo test model::tests`
Expected: compile error, `no variant named Cache` / `NotApplicable`.

- [ ] **Step 3: Add the variants**

In `src-tauri/src/model.rs`, extend `CandidateKind`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CandidateKind {
    ProjectFolder,
    /// A tool's global cache at a fixed location (`sources::caches`).
    Cache,
}
```

and change the doc comment on `Candidate` from "`id` is the path." to "`id` is the path for a project folder, `cache:<key>` for a cache (`path` is always the folder)."

In `src-tauri/src/git.rs`, extend `GitBadge`:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitBadge {
    Clean,
    Dirty,
    NoGit,
    Unknown,
    /// Not a project item (caches): git doesn't apply.
    NotApplicable,
}
```

- [ ] **Step 4: Run the tests**

Run: `cargo test` then `cargo clippy --all-targets -- -D warnings`
Expected: all pass, no warnings (the only `match c.badge`, in `defaults::tick_decision`, has a `_ =>` arm, so nothing else changes).

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/model.rs src-tauri/src/git.rs
git commit -m "feat(model): cache candidate kind and a not-applicable git badge"
```

---

### Task 2: Shared re-check helpers and user-only exclusions

The cache source needs the same "still the scanned folder", "measure alone" and "delete and report" steps the project clean uses, plus a `SkipSet` with only the user's exclusions. This task adds them without changing `clean.rs` yet (Task 3 switches it over).

**Files:** Modify `src-tauri/src/safety.rs`, `src-tauri/src/size.rs`, `src-tauri/src/delete.rs`, `src-tauri/src/sources/project.rs`.

- [ ] **Step 1: Write the failing tests**

Append to the `tests` module in `src-tauri/src/safety.rs`:

```rust
    #[test]
    fn still_same_folder_checks_presence_links_and_canonical() {
        let (_t, root) = tmp();
        let d = root.join("d");
        fs::create_dir_all(&d).unwrap();
        let canon = fs::canonicalize(&d).unwrap().to_string_lossy().into_owned();
        assert_eq!(still_same_folder(&d, &canon), Ok(()));
        assert_eq!(still_same_folder(&d, "elsewhere"), Err("Moved or replaced since the scan"));
        let other = root.join("other");
        fs::create_dir_all(&other).unwrap();
        fs::remove_dir(&d).unwrap();
        assert_eq!(still_same_folder(&d, &canon), Err("No longer exists"));
        junction(&d, &other);
        assert_eq!(still_same_folder(&d, &canon), Err("Moved or replaced since the scan"));
    }
```

Append to the `tests` module in `src-tauri/src/size.rs`:

```rust
    #[test]
    fn links_inside_are_counted_never_followed() {
        let (_g, t) = tmp();
        write(&t.join("outside").join("big.bin"), 500_000);
        let c = t.join("cand");
        write(&c.join("a.bin"), 10);
        assert_eq!(size(&c).links, 0);
        fs::create_dir_all(c.join("sub")).unwrap();
        junction(&c.join("sub").join("link"), &t.join("outside"));
        let m = size(&c);
        assert_eq!(m.links, 1);
        assert!(m.bytes < 500_000, "the link's target is not counted");
    }

    #[test]
    fn measure_alone_uses_a_fresh_link_set() {
        let (_g, t) = tmp();
        write(&t.join("x/a.bin"), 100_000);
        fs::create_dir(t.join("y")).unwrap();
        fs::hard_link(t.join("x/a.bin"), t.join("y/a.bin")).unwrap();
        assert!(measure_alone(&t.join("x")).unwrap().bytes >= 100_000);
        assert!(measure_alone(&t.join("y")).unwrap().bytes >= 100_000, "alone, the link counts");
        assert!(measure_alone(&t.join("nope")).is_none());
    }
```

Append to the `tests` module in `src-tauri/src/delete.rs`:

```rust
    #[test]
    fn delete_counted_reports_freed_and_treats_gone_as_freed() {
        let (_t, root) = tmp();
        let c = root.join("cache");
        write(&c.join("a.bin"), 10);
        assert_eq!(delete_counted(&c, 4096), CleanOutcome::Freed { bytes: 4096 });
        assert!(!c.exists());
        assert_eq!(delete_counted(&c, 7), CleanOutcome::Freed { bytes: 7 }, "already gone");
    }

    #[test]
    fn delete_moved_aside_leaves_nothing_behind() {
        let (_t, root) = tmp();
        let c = root.join("cache");
        write(&c.join("a").join("b.bin"), 10);
        write(&root.join("sibling").join("keep.txt"), 10);
        assert_eq!(delete_moved_aside(&c, 99), CleanOutcome::Freed { bytes: 99 });
        let left: Vec<_> = fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("sibling")]);
    }

    #[test]
    fn a_folder_in_use_is_never_left_half_deleted_at_its_path() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_t, root) = tmp();
        let c = root.join("src");
        write(&c.join("a").join("one.rs"), 10);
        write(&c.join("b").join("two.rs"), 10);
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(c.join("b").join("two.rs")).unwrap();
        let out = delete_moved_aside(&c, 20);
        drop(held);
        if c.exists() {
            // The rename was refused: nothing was touched.
            assert!(matches!(out, CleanOutcome::Skipped { .. }), "{out:?}");
            assert!(c.join("a").join("one.rs").exists());
        } else {
            // Moved aside, then stopped at the held file: the cache path is
            // simply missing, never half-emptied.
            assert!(matches!(out, CleanOutcome::Partial { .. } | CleanOutcome::Failed { .. }), "{out:?}");
        }
    }

    #[test]
    fn a_link_swapped_in_is_put_back_and_skipped() {
        let (_t, root) = tmp();
        write(&root.join("precious").join("keep.txt"), 10);
        junction(&root.join("cache"), &root.join("precious"));
        let out = delete_moved_aside(&root.join("cache"), 1);
        assert!(matches!(out, CleanOutcome::Skipped { .. }), "{out:?}");
        assert!(crate::platform::is_reparse(&root.join("cache")).unwrap(), "link put back");
        assert!(root.join("precious").join("keep.txt").exists());
    }
```

Append to the `tests` module in `src-tauri/src/sources/project.rs`:

```rust
    #[test]
    fn user_only_keeps_user_exclusions_but_no_protected_areas() {
        let (_t, root) = tmp();
        let skip = SkipSet::user_only(
            &[format!(" {} ", root.join("a").display()), "  ".into()],
            &["keep".into()],
        );
        assert!(skip.skips_path(&root.join("a").join("x")));
        assert!(!skip.skips_path(&root.join("b")));
        assert!(skip.skips_any_name(&root.join("keep").join("x")));
        assert!(!skip.skips_path(Path::new(r"\\srv\share\code")), "blank entry ignored");
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let npm = norm(Path::new(&local)).join("npm-cache");
            assert!(SkipSet::standard(&[], &[]).skips_path(&npm), "setup: protected for projects");
            assert!(!skip.skips_path(&npm), "not protected for caches");
        }
    }
```

- [ ] **Step 2: Run to see them fail**

Run: `cargo test`
Expected: compile errors: `still_same_folder`, `measure_alone`, `delete_counted`, `delete_moved_aside`, `SkipSet::user_only` and the `links` field don't exist. (In `delete.rs` tests, change the import to `use crate::testutil::{junction, tmp, write};`. `fs` and, after Step 3, `CleanOutcome` come in through `use super::*`.)

- [ ] **Step 3: Implement**

In `src-tauri/src/safety.rs`, add below `no_links_on_path`:

```rust
/// The folder at `path` is still the one scanned: present, not itself a link,
/// the same canonical path as at scan time (`canonical`), and no link on any
/// ancestor. Never follows links.
pub fn still_same_folder(path: &Path, canonical: &str) -> Result<(), &'static str> {
    match platform::is_reparse(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("No longer exists"),
        Err(_) => return Err("Path can't be read"),
        Ok(true) => return Err("Moved or replaced since the scan"),
        Ok(false) => {}
    }
    let canon = fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    if canon.is_empty() || canon != canonical {
        return Err("Moved or replaced since the scan");
    }
    no_links_on_path(path)
}
```

In `src-tauri/src/size.rs`, add a field to `Measured`:

```rust
    /// Links (junctions, symlinks, mount points) met inside: counted, never
    /// followed. A tool cleaning the folder might follow them.
    pub links: u64,
```

and in `size_of` declare `let mut links = 0u64;` next to `unreadable`, change the reparse branch of the entries loop to

```rust
            if e.attributes & ATTR_REPARSE_POINT != 0 {
                links += 1;
                continue;
            }
```

and return `Ok(Measured { bytes, pnpm, has_git, unreadable, links })`.

Then add below `size_of`:

```rust
/// What deleting `path` on its own would free: its own hard-link set, no
/// cancel. `None` if it can't be measured.
pub fn measure_alone(path: &Path) -> Option<Measured> {
    size_of(path, &Seen::default(), &AtomicBool::new(false)).ok()
}
```

In `src-tauri/src/delete.rs`, add the imports and function:

```rust
use crate::model::CleanOutcome;
use crate::size;

/// Delete `path`, just measured at `before` bytes, and say what was freed.
/// The caller has run every safety check immediately before.
pub fn delete_counted(path: &Path, before: u64) -> CleanOutcome {
    match delete_tree(path) {
        Ok(()) => CleanOutcome::Freed { bytes: before },
        // Reported an error but the folder is gone (e.g. a late error on the
        // top folder after its contents went): everything was freed.
        Err(_) if fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) => {
            CleanOutcome::Freed { bytes: before }
        }
        Err(e) => {
            let remaining = size::measure_alone(path).map_or(before, |m| m.bytes);
            if remaining < before {
                CleanOutcome::Partial { freed: before - remaining, reason: e.to_string() }
            } else {
                CleanOutcome::Failed { reason: e.to_string() }
            }
        }
    }
}
```

Also in `src-tauri/src/delete.rs` (add `use std::sync::atomic::{AtomicU64, Ordering};` and `use crate::platform;`):

```rust
static ASIDE: AtomicU64 = AtomicU64::new(0);

/// Delete a cache folder its tool would trust even half-deleted (Cargo's
/// `.cargo-ok`, Gradle's layout): move it aside in one rename, then delete the
/// moved copy. If something inside is in use, the rename fails and nothing is
/// touched. A delete that stops part-way leaves only the moved-aside copy,
/// never a half-emptied cache at the tool's path.
pub fn delete_moved_aside(path: &Path, before: u64) -> CleanOutcome {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return CleanOutcome::Skipped { reason: "Not a folder Sweep can move".into() };
    };
    let mut aside_name = name.to_os_string();
    aside_name.push(format!(".sweep-deleting-{}-{}", std::process::id(), ASIDE.fetch_add(1, Ordering::Relaxed)));
    let aside = parent.join(aside_name);
    if let Err(e) = fs::rename(path, &aside) {
        return CleanOutcome::Skipped { reason: format!("In use; close the program using it and try again ({e})") };
    }
    // The rename moved whatever sat at `path`. A link swapped in after the
    // last check moves as a link: put it back, touch nothing.
    match platform::is_reparse(&aside) {
        Ok(false) => {}
        _ => {
            let _ = fs::rename(&aside, path);
            return CleanOutcome::Skipped { reason: "Moved or replaced since the scan".into() };
        }
    }
    match delete_counted(&aside, before) {
        CleanOutcome::Partial { freed, reason } => CleanOutcome::Partial {
            freed,
            reason: format!("{reason}; the rest is in {}", aside.display()),
        },
        CleanOutcome::Failed { reason } => CleanOutcome::Failed {
            reason: format!("{reason}; the folder is now {}", aside.display()),
        },
        done => done,
    }
}
```

In `src-tauri/src/sources/project.rs`, make the trimming shared and add `user_only`. Replace `SkipSet::standard` (today it trims inline with a "blank entry keys as `\`" comment) and add the new constructor and helper:

```rust
/// Path exclusions as the user typed them: trimmed, blank entries dropped (a
/// blank entry would key as `\`, a prefix of every UNC path).
fn user_paths(path_exclusions: &[String]) -> Vec<PathBuf> {
    path_exclusions
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

impl SkipSet {
    // `new` unchanged.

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
        prefixes.extend(user_paths(path_exclusions));
        let users_root = env("USERPROFILE").and_then(|p| p.parent().map(Path::to_path_buf));
        SkipSet::new(prefixes, name_exclusions, users_root)
    }

    /// Only the user's own exclusions: no protected roots, no tool areas. For
    /// sources allowed into tool areas at exact known locations (caches);
    /// never for the project walker.
    pub fn user_only(path_exclusions: &[String], name_exclusions: &[String]) -> Self {
        SkipSet::new(user_paths(path_exclusions), name_exclusions, None)
    }

    // skips_path, skips_name, skips_any_name, in_tool_area unchanged.
}
```

- [ ] **Step 4: Run the tests**

Run: `cargo test` then `cargo clippy --all-targets -- -D warnings`
Expected: all pass, including `blank_path_exclusions_are_ignored` and `path_exclusions_are_trimmed`. The new helpers are used only by tests so far: mark the ones clippy names as dead code with the "used from Task 8" line (Conventions). Task 3 may drop the marker from the ones it starts using (`still_same_folder`, `measure_alone`, `delete_counted`).

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/safety.rs src-tauri/src/size.rs src-tauri/src/delete.rs src-tauri/src/sources/project.rs
git commit -m "refactor: shared re-check, measure and delete helpers; user-only exclusions"
```

---

### Task 3: The `Source` trait, with project folders behind it

A pure refactor plus three generic guarantees: a folder is never listed twice even if two sources report it, no candidate of any kind lies inside another, and kinds no source owns are never cleaned. Step 1's stop flag, per-item settings re-read, shared `GitCache`, unborn-HEAD tick reason and nested-candidate drop all carry over. All step-1 tests must still pass.

**Files:** Rewrite `src-tauri/src/sources/mod.rs`; modify `src-tauri/src/sources/project.rs`, `src-tauri/src/defaults.rs`, `src-tauri/src/sweep.rs`, `src-tauri/src/clean.rs`, `src-tauri/src/clean_cmds.rs`.

- [ ] **Step 1: Write `src-tauri/src/sources/mod.rs`** (today it is only a doc line and `pub mod project;`)

```rust
//! Where candidates come from. Each source finds its own candidates, says
//! what a fresh measurement rules out, and re-checks and cleans its own items.
pub mod project;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::git::GitCache;
use crate::model::{Candidate, CandidateKind, CleanOutcome};
use crate::size::Measured;
use crate::store::Settings;
use project::{SkipSet, WalkStats};

/// What every source gets during a scan.
pub struct ScanCtx<'a> {
    pub now: i64,
    pub age_days: u32,
    pub cancel: &'a AtomicBool,
    /// Folders that couldn't be read while looking (shown in the footer).
    pub stats: &'a WalkStats,
}

pub trait Source: Send + Sync {
    /// The kind of candidate this source finds and cleans (one source per kind).
    fn kind(&self) -> CandidateKind;
    /// Report each candidate to `found`: eligibility assessed, size unknown,
    /// tick decided as far as it can be without a size. Never fails as a
    /// whole: a problem becomes a refused row or a skipped-folder count.
    fn detect(&self, ctx: &ScanCtx, found: &(dyn Fn(Candidate) + Sync));
    /// After sizing (`c.size` is set): may set a note, and re-decide the tick
    /// if it depends on the size (caches). Returns a reason if the
    /// measurement rules the candidate out (a repository inside, an
    /// unreadable subfolder); the caller then refuses it.
    fn after_measure(&self, c: &mut Candidate, m: &Measured, now: i64, age_days: u32) -> Option<&'static str>;
    /// Is this (stored) candidate excluded by the user's current settings?
    fn excluded_now(&self, c: &Candidate) -> bool;
    /// Re-run every check and clean one eligible candidate of this kind.
    fn clean(&self, c: &Candidate, dry_run: bool) -> CleanOutcome;
}

pub type Sources = Vec<Box<dyn Source>>;

/// Builds the sources from the settings as they are *now*, sharing the
/// clean's one git cache. A clean calls it once per item, so exclusions
/// added mid-clean apply. `Err` = settings unreadable: the item is skipped.
pub type SourcesNow<'a> = dyn Fn(&Arc<GitCache>) -> Result<Sources, String> + Sync + 'a;

/// May items of this kind be cleaned alongside each other? Project folders
/// only; everything else (tool commands) runs one at a time, after them.
pub fn cleans_in_parallel(kind: CandidateKind) -> bool {
    kind == CandidateKind::ProjectFolder
}

pub fn source_for(sources: &[Box<dyn Source>], kind: CandidateKind) -> Option<&dyn Source> {
    sources.iter().find(|s| s.kind() == kind).map(|s| s.as_ref())
}

/// The sources for a real scan or clean, from the user's settings. `git` is
/// shared by every build during one clean (`Arc::default()` for a scan).
pub fn standard(settings: &Settings, git: Arc<GitCache>) -> Sources {
    vec![Box::new(project::ProjectSource::new(
        settings.roots.iter().map(PathBuf::from).collect(),
        SkipSet::standard(&settings.path_exclusions, &settings.name_exclusions),
        git,
    ))]
}

/// Project folders only, for tests.
#[cfg(test)]
pub fn projects_only(roots: Vec<PathBuf>, skip: SkipSet) -> Sources {
    vec![Box::new(project::ProjectSource::new(roots, skip, Arc::default()))]
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::sync::Mutex;

    /// Reports fixed candidates; cleaning records the id and frees nothing.
    pub struct FakeSource {
        pub kind: CandidateKind,
        pub items: Vec<Candidate>,
        pub cleaned: Mutex<Vec<String>>,
    }

    impl FakeSource {
        pub fn new(kind: CandidateKind, items: Vec<Candidate>) -> Self {
            FakeSource { kind, items, cleaned: Mutex::new(Vec::new()) }
        }
    }

    impl Source for FakeSource {
        fn kind(&self) -> CandidateKind {
            self.kind
        }
        fn detect(&self, _: &ScanCtx, found: &(dyn Fn(Candidate) + Sync)) {
            for c in &self.items {
                found(c.clone());
            }
        }
        fn after_measure(&self, _: &mut Candidate, _: &Measured, _: i64, _: u32) -> Option<&'static str> {
            None
        }
        fn excluded_now(&self, _: &Candidate) -> bool {
            false
        }
        fn clean(&self, c: &Candidate, _: bool) -> CleanOutcome {
            self.cleaned.lock().unwrap().push(c.id.clone());
            CleanOutcome::Freed { bytes: 0 }
        }
    }
}
```

- [ ] **Step 2: Move the tick setter into `defaults.rs`**

Add to `src-tauri/src/defaults.rs` (below `tick_decision`; this is `sweep.rs`'s private `set_tick`, made public):

```rust
/// Sets `pre_ticked` and, for eligible items, `tick_reason` from `tick_decision`.
pub fn apply_tick(c: &mut Candidate, now: i64, age_days: u32) {
    let d = tick_decision(c, now, age_days);
    c.pre_ticked = d.is_ok();
    c.tick_reason = if c.eligible { d.err() } else { None };
}
```

In the doc comment on `GIT_UNKNOWN`, change `` `sweep::build_candidate` `` to `` `sources::project::build_candidate` ``.

- [ ] **Step 3: Add `ProjectSource` to `src-tauri/src/sources/project.rs`**

Add these imports at the top (keep the existing ones: `fs`, `MetadataExt`, `Path`/`PathBuf`, the atomics, rayon, `Excluder`, `platform`, `rules`):

```rust
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use crate::defaults;
use crate::delete;
use crate::git::GitCache;
use crate::model::{Candidate, CandidateKind, CleanOutcome};
use crate::safety;
use crate::size::{self, Measured};
use super::{ScanCtx, Source};
```

(`project.rs` is imported by `safety.rs` and `git.rs` for `try_norm`/`SkipSet`; the new `crate::safety` import is a module cycle, which Rust allows.)

Add above `#[cfg(test)]` (this is `sweep.rs`'s `build_candidate`, with its unborn-HEAD tick reason, and `PNPM_NOTE`, and `clean.rs`'s `clean_one`, moved; behaviour unchanged):

```rust
pub const PNPM_NOTE: &str =
    "Shared with the pnpm store: deleting it may free little while the store remains";

/// Project build folders under the user's roots.
pub struct ProjectSource {
    roots: Vec<PathBuf>,
    skip: SkipSet,
    /// Repo facts, cached for one scan or shared by every item of one clean.
    git: Arc<GitCache>,
}

impl ProjectSource {
    pub fn new(roots: Vec<PathBuf>, skip: SkipSet, git: Arc<GitCache>) -> Self {
        ProjectSource { roots, skip, git }
    }
}

/// What a fresh measurement rules out: a repository somewhere inside, or a
/// subfolder that can't be listed (a repository could hide in one).
fn refusal(m: &Measured) -> Option<&'static str> {
    if m.has_git {
        Some("Contains a git repository")
    } else if m.unreadable > 0 {
        Some("Part of it can't be read")
    } else {
        None
    }
}

pub fn build_candidate(path: &Path, skip: &SkipSet, git: &GitCache, now: i64, age_days: u32) -> Candidate {
    let a = safety::assess(path, skip, git);
    let unknown_reason = a.unknown_reason.clone();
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
    defaults::apply_tick(&mut c, now, age_days);
    // "Git state unknown" made specific when it can be (a repository with
    // no commits on the current branch).
    if c.tick_reason.as_deref() == Some(defaults::GIT_UNKNOWN) {
        if let Some(why) = unknown_reason {
            c.tick_reason = Some(why);
        }
    }
    c
}

impl Source for ProjectSource {
    fn kind(&self) -> CandidateKind {
        CandidateKind::ProjectFolder
    }

    fn detect(&self, ctx: &ScanCtx, found: &(dyn Fn(Candidate) + Sync)) {
        // Overlapping roots reach the same folder twice: assess it once.
        let ids = Mutex::new(HashSet::new());
        find_candidates(&self.roots, &self.skip, ctx.cancel, ctx.stats, &|f: Found| {
            if !ids.lock().unwrap().insert(f.path.to_string_lossy().into_owned()) {
                return;
            }
            found(build_candidate(&f.path, &self.skip, &self.git, ctx.now, ctx.age_days));
        });
    }

    fn after_measure(&self, c: &mut Candidate, m: &Measured, _now: i64, _age_days: u32) -> Option<&'static str> {
        if m.pnpm {
            c.note = Some(PNPM_NOTE.to_string());
        }
        // The tick doesn't depend on the size: left as detected (re-ticking
        // here would lose the unborn-HEAD reason set by `build_candidate`).
        refusal(m)
    }

    fn excluded_now(&self, c: &Candidate) -> bool {
        let path = norm(Path::new(&c.path));
        self.skip.skips_path(&path) || self.skip.skips_any_name(&path) || self.skip.skips_name(&c.folder)
    }

    fn clean(&self, c: &Candidate, dry_run: bool) -> CleanOutcome {
        let path = Path::new(&c.path);
        let skipped = |r: &str| CleanOutcome::Skipped { reason: r.to_string() };
        if let Err(reason) = safety::still_same_folder(path, &c.canonical) {
            return skipped(reason);
        }
        if let Err(reason) = safety::assess(path, &self.skip, &self.git).eligible {
            return CleanOutcome::Skipped { reason };
        }
        // Fresh measurement; it also re-checks for a repository at any depth,
        // and for subfolders it can't list.
        let Some(m) = size::measure_alone(path) else {
            return skipped("Can't be read right now");
        };
        if let Some(reason) = refusal(&m) {
            return skipped(reason);
        }
        // The checks above (git, a full measure) can take tens of seconds:
        // re-check the folder and its ancestors for links right before
        // deleting. A gap remains between this check and `delete_tree`; there
        // `remove_dir_all` removes a link swapped in at the top as a link,
        // never following it, but an ancestor swapped in that window is
        // resolved by name.
        if let Err(reason) = safety::still_same_folder(path, &c.canonical) {
            return skipped(reason);
        }
        if dry_run {
            return CleanOutcome::DryRun { bytes: m.bytes };
        }
        delete::delete_counted(path, m.bytes)
    }
}
```

- [ ] **Step 4: Rewrite the non-test part of `src-tauri/src/sweep.rs`**

Everything above `#[cfg(test)]` becomes:

```rust
//! Scan pipeline: every source finds its candidates (in parallel), then all
//! are sized, project folders first. Reports through a `ScanSink` so the
//! Tauri layer can stream events and tests can collect.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use rayon::prelude::*;

use crate::defaults;
use crate::model::{now_secs, Candidate, CandidateKind, ScanResult};
use crate::size::{self, Seen};
use crate::sources::project::{nested_in_another, WalkStats};
use crate::sources::{self, ScanCtx, Sources};

pub trait ScanSink: Sync {
    fn found(&self, c: &Candidate);
    fn sized(&self, id: &str, size: u64, note: Option<&str>);
}

pub struct ScanInput {
    pub scan_id: String,
    pub now: i64,
    pub age_days: u32,
    pub sources: Sources,
}

/// Mark a candidate never-deletable after sizing, keeping an earlier reason.
fn refuse(c: &mut Candidate, reason: &str, now: i64, age_days: u32) {
    if c.eligible {
        c.eligible = false;
        c.reason = Some(reason.to_string());
    }
    defaults::apply_tick(c, now, age_days);
}

/// The first report wins, by id and by folder (canonical path), before any
/// event goes out: no folder is listed, or cleaned, twice, even when two
/// sources reach it.
#[derive(Default)]
struct FirstSeen {
    ids: HashSet<String>,
    folders: HashSet<String>,
}

impl FirstSeen {
    fn admit(&mut self, c: &Candidate) -> bool {
        let folder = c.canonical.to_lowercase();
        if self.ids.contains(&c.id) || (!folder.is_empty() && self.folders.contains(&folder)) {
            return false;
        }
        self.ids.insert(c.id.clone());
        if !folder.is_empty() {
            self.folders.insert(folder);
        }
        true
    }
}

/// Drop every candidate that lies inside another. A root inside a candidate
/// (`C:\p` and `C:\p\target\sub`) reports folders the outer candidate
/// already covers; judged on paths (step 1) and, across every kind, on
/// canonical folders, so no two cleans can overlap. Candidates without a
/// canonical path are left out of the second check: an empty path would key
/// as `\`, a prefix of every `\\?\` path. The UI drops the others at the
/// `scan-done` reload.
fn drop_nested(cands: &mut Vec<Candidate>) {
    let paths: Vec<PathBuf> = cands.iter().map(|c| PathBuf::from(&c.path)).collect();
    let mut nested = nested_in_another(&paths);
    let with_canon: Vec<usize> = (0..cands.len()).filter(|&i| !cands[i].canonical.is_empty()).collect();
    let canon: Vec<PathBuf> = with_canon.iter().map(|&i| PathBuf::from(&cands[i].canonical)).collect();
    for (k, inner) in nested_in_another(&canon).into_iter().enumerate() {
        if inner {
            nested[with_canon[k]] = true;
        }
    }
    let mut nested = nested.into_iter();
    cands.retain(|_| !nested.next().unwrap_or(false));
}

pub fn run_scan(input: &ScanInput, cancel: &AtomicBool, sink: &dyn ScanSink) -> ScanResult {
    let stats = WalkStats::default();
    let ctx = ScanCtx { now: input.now, age_days: input.age_days, cancel, stats: &stats };
    let found = Mutex::new(Vec::new());
    let first = Mutex::new(FirstSeen::default());
    input.sources.par_iter().for_each(|s| {
        s.detect(&ctx, &|c: Candidate| {
            if !first.lock().unwrap().admit(&c) {
                return;
            }
            sink.found(&c);
            found.lock().unwrap().push(c);
        })
    });
    let mut cands = found.into_inner().unwrap();
    drop_nested(&mut cands);

    // One hard-link set for the whole scan, project folders measured first:
    // a file a pnpm project hard-links from the store counts toward the
    // project, so the store shows roughly what pruning can free.
    let seen = Seen::default();
    for projects in [true, false] {
        cands
            .par_iter_mut()
            .filter(|c| (c.kind == CandidateKind::ProjectFolder) == projects)
            .for_each(|c| size_one(c, input, &seen, cancel, sink));
    }
    cands.sort_by_key(|c| std::cmp::Reverse(c.size));

    ScanResult {
        scan_id: input.scan_id.clone(),
        started_at: input.now,
        finished_at: Some(now_secs()),
        candidates: cands,
        skipped_dirs: stats.skipped_unreadable.load(Ordering::Relaxed),
        cancelled: cancel.load(Ordering::Relaxed),
    }
}

fn size_one(c: &mut Candidate, input: &ScanInput, seen: &Seen, cancel: &AtomicBool, sink: &dyn ScanSink) {
    let (now, age_days) = (input.now, input.age_days);
    match size::size_of(Path::new(&c.path), seen, cancel) {
        Ok(m) => {
            c.size = Some(m.bytes);
            // A kind no source owns can't be checked: refused. A source whose
            // tick depends on the size re-ticks inside `after_measure`.
            let refusal = match sources::source_for(&input.sources, c.kind) {
                Some(s) => s.after_measure(c, &m, now, age_days),
                None => Some("Sweep can't check this kind of item"),
            };
            // The UI picks refusals and late ticks up from the final results
            // (`scan-done` → reload).
            if let Some(reason) = refusal {
                refuse(c, reason, now, age_days);
            }
            sink.sized(&c.id, m.bytes, c.note.as_deref());
        }
        // Cancelled before the deep checks (repository, unreadable
        // subfolders) ran: left eligible, but never pre-ticked. Clean
        // re-measures before deleting anyway.
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
            c.pre_ticked = false;
            if c.eligible {
                c.tick_reason = Some("Not fully checked (scan cancelled)".to_string());
            }
        }
        // Couldn't be measured, so the deep checks never ran: refused.
        Err(e) => {
            c.note = Some(format!("Could not measure: {e}"));
            refuse(c, "Can't be read", now, age_days);
        }
    }
}
```

In the `tests` module of `sweep.rs`, replace the imports and the `input` helper, and add `input_roots`:

```rust
    use super::*;
    use crate::git::GitBadge;
    use crate::sources::fake::FakeSource;
    use crate::sources::project::SkipSet;
    use crate::sources::projects_only;
    use crate::testutil::{tmp, write, Deny};
    use std::fs;

    // VecSink unchanged. (`Path`, `PathBuf`, `Mutex` and the atomics come
    // from `super::*`; `fs` no longer does, `sweep.rs` stops importing it.)

    pub fn input(root: &Path) -> ScanInput {
        input_roots(vec![root.to_path_buf()])
    }

    fn input_roots(roots: Vec<PathBuf>) -> ScanInput {
        ScanInput {
            scan_id: "s1".into(),
            now: now_secs(),
            age_days: 30,
            sources: projects_only(roots, SkipSet::new(Vec::<PathBuf>::new(), &[], None)),
        }
    }
```

In `overlapping_roots_report_each_candidate_once`, replace the `let inp = ScanInput { roots: …, ..input(&root) };` statement with:

```rust
        let inp = input_roots(vec![root.join("a"), root.join("a/b"), root.join("a")]);
```

In `candidate_inside_another_candidate_is_dropped`, replace `let mut i = input(&root);` and `i.roots.push(root.join("p/target/sub"));` with:

```rust
        let i = input_roots(vec![root.clone(), root.join("p/target/sub")]);
```

`old_input` (`ScanInput { now: …, ..input(root) }`) and every other test stay as they are; `project_inside_a_repo_with_no_commits_says_so` checks that the unborn-HEAD reason survived the move.

Append these tests to the module:

```rust
    #[test]
    fn a_folder_two_sources_report_is_listed_once() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/a.bin"), 10);
        let mut inp = input(&root);
        let first = run_scan(&inp, &AtomicBool::new(false), &VecSink::default());
        let mut dup = first.candidates[0].clone();
        dup.id = "cache:dup".into();
        dup.kind = CandidateKind::Cache;
        inp.sources.push(Box::new(FakeSource::new(CandidateKind::Cache, vec![dup])));
        let sink = VecSink::default();
        let r = run_scan(&inp, &AtomicBool::new(false), &sink);
        assert_eq!(r.candidates.len(), 1, "{:?}", r.candidates.iter().map(|c| &c.id).collect::<Vec<_>>());
        assert_eq!(sink.found.lock().unwrap().len(), 1);
        assert_eq!(sink.sized.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_candidate_inside_another_of_any_kind_is_dropped() {
        // Another source reports a folder inside a project candidate (judged
        // on the canonical folder; its stated path is elsewhere).
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/sub/a.bin"), 10);
        let mut inp = input(&root);
        let outer = run_scan(&inp, &AtomicBool::new(false), &VecSink::default()).candidates[0].clone();
        let mut inner = outer.clone();
        inner.id = "cache:inner".into();
        inner.kind = CandidateKind::Cache;
        inner.path = root.join("elsewhere").to_string_lossy().into_owned();
        inner.canonical = format!(r"{}\sub", outer.canonical);
        inp.sources.push(Box::new(FakeSource::new(CandidateKind::Cache, vec![inner])));
        let r = run_scan(&inp, &AtomicBool::new(false), &VecSink::default());
        let ids: Vec<&str> = r.candidates.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec![outer.id.as_str()]);
    }
```

- [ ] **Step 5: Rewrite the non-test part of `src-tauri/src/clean.rs`**

Step 1 has `run_clean_live(cands, skip_now, stop, dry_run, on_item)`, a test-only `run_clean(cands, skip, dry_run, on_item)` with fixed exclusions, and `run_each`, which holds one `GitCache` for the clean and checks the `stop` flag before every item (`STOPPED`, "Stopped by you"). This step keeps all three behaviours with sources instead of a `SkipSet`: per-item settings, one git cache per clean, and the stop check, now before every item of both phases. Everything above `#[cfg(test)]` becomes the following; `run_clean_live`, the old `run_clean`, `run_each`, `measure`, `still_same_folder` and `clean_one` go (their logic now lives in `ProjectSource` and Task 2's helpers). `STOPPED` stays.

```rust
//! Clean pipeline: every item is re-checked and cleaned by its own source.
//! Project folders go up to 4 at once; other kinds (tool commands) one at a
//! time, after them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rayon::prelude::*;

use crate::git::GitCache;
use crate::model::{Candidate, CleanItemResult, CleanOutcome};
use crate::sources::{self, SourcesNow};

/// Why an item not started before the user stopped the clean was skipped.
pub const STOPPED: &str = "Stopped by you";

/// Cleans `cands` and reports each result as it finishes.
///
/// Every item gets sources built from the settings as they are right before
/// it starts (`sources_now`, given the clean's one git cache), so an
/// exclusion added mid-clean ("Never sweep this") still protects the items
/// not yet started; an `Err` skips the item.
///
/// Once `stop` is set, no further item starts, in either phase: items
/// already running finish (a cache tool runs to its end or its timeout),
/// every other one is skipped ("Stopped by you").
///
/// Results come back parallel kinds first, then the rest in the caller's
/// order. Each item's bytes are measured on their own, so a file hard-linked
/// into two cleaned items counts in both: summed totals may overstate.
pub fn run_clean(
    cands: &[Candidate],
    sources_now: &SourcesNow,
    stop: &AtomicBool,
    dry_run: bool,
    on_item: &(dyn Fn(&CleanItemResult) + Sync),
) -> Vec<CleanItemResult> {
    let git = Arc::new(GitCache::default());
    let one = |c: &Candidate| {
        let outcome = if stop.load(Ordering::SeqCst) {
            CleanOutcome::Skipped { reason: STOPPED.to_string() }
        } else {
            clean_one(c, sources_now, &git, dry_run)
        };
        let r = CleanItemResult { id: c.id.clone(), outcome };
        on_item(&r);
        r
    };
    let (par, seq): (Vec<&Candidate>, Vec<&Candidate>) =
        cands.iter().partition(|c| sources::cleans_in_parallel(c.kind));
    let work = || par.par_iter().map(|&c| one(c)).collect::<Vec<_>>();
    let mut out = match rayon::ThreadPoolBuilder::new().num_threads(4).build() {
        Ok(pool) => pool.install(work),
        // No dedicated pool (out of threads/handles): run on the global one.
        Err(_) => work(),
    };
    // After the parallel kinds: deleting a pnpm project's node_modules
    // before the store is pruned lets the prune free more.
    for c in seq {
        out.push(one(c));
    }
    out
}

fn clean_one(c: &Candidate, sources_now: &SourcesNow, git: &Arc<GitCache>, dry_run: bool) -> CleanOutcome {
    // Never act on a row the scan refused, whatever the caller sent.
    if !c.eligible {
        return CleanOutcome::Skipped {
            reason: c.reason.clone().unwrap_or_else(|| "Not eligible".into()),
        };
    }
    // Settings as they are now: never defaults standing in for unread exclusions.
    let sources = match sources_now(git) {
        Ok(s) => s,
        Err(reason) => return CleanOutcome::Skipped { reason },
    };
    match sources::source_for(&sources, c.kind) {
        Some(s) => s.clean(c, dry_run),
        None => CleanOutcome::Skipped { reason: "Sweep can't clean this kind of item".into() },
    }
}
```

In the `tests` module of `clean.rs`, replace the imports, `none()` and `scan()` (keep `Quiet` and `project` as they are):

```rust
    use super::*;
    use crate::model::{now_secs, CandidateKind};
    use crate::sources::fake::FakeSource;
    use crate::sources::project::SkipSet;
    use crate::sources::{projects_only, Sources};
    use crate::sweep::{run_scan, ScanInput, ScanSink};
    use crate::testutil::{junction, tmp, write, Deny};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    // Quiet unchanged. (`AtomicBool`, `Ordering`, `Arc` and `GitCache` come
    // from `super::*`; `fs` and `Path` no longer do.)

    fn none() -> SkipSet {
        SkipSet::new(Vec::<PathBuf>::new(), &[], None)
    }

    /// The project source as a clean uses it (roots don't matter for cleaning).
    fn projects() -> Sources {
        projects_only(vec![], none())
    }

    /// A clean with no exclusions that is never stopped (what step 1's
    /// test-only `run_clean` was).
    fn run(c: &[Candidate], dry_run: bool, on_item: &(dyn Fn(&CleanItemResult) + Sync)) -> Vec<CleanItemResult> {
        let srcs = |_: &Arc<GitCache>| -> Result<Sources, String> { Ok(projects()) };
        run_clean(c, &srcs, &AtomicBool::new(false), dry_run, on_item)
    }

    fn scan(root: &Path) -> Vec<Candidate> {
        let input = ScanInput {
            scan_id: "s".into(),
            now: now_secs(),
            age_days: 30,
            sources: projects_only(vec![root.to_path_buf()], none()),
        };
        run_scan(&input, &AtomicBool::new(false), &Quiet).candidates
    }
```

Replace every fixed-exclusions call (`deletes_and_reports_freed`, `dry_run_deletes_nothing`, `marker_removed_since_scan_is_skipped`, `folder_swapped_for_junction_is_skipped`, `repo_created_inside_since_scan_is_skipped`, `subfolder_unreadable_since_scan_is_skipped`, `ineligible_candidate_is_skipped_untouched`, `progress_callback_fires_per_item`) with `run`:

```bash
sed -i 's/run_clean(&c, &none(), /run(\&c, /g' src/clean.rs
```

Port step 1's three `run_clean_live` tests to sources (their assertions stay):

In `exclusion_added_mid_clean_is_honoured`, replace the `now` closure and the call with:

```rust
        let now = |_: &Arc<GitCache>| -> Result<Sources, String> {
            let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let excluded = if n == 0 { vec![] } else { vec![root.clone()] };
            Ok(projects_only(vec![], SkipSet::new(excluded, &[], None)))
        };
        let r = run_clean(&c, &now, &AtomicBool::new(false), true, &|_| {});
```

In `unreadable_exclusions_skip_the_item`, replace the call with:

```rust
        let unreadable = |_: &Arc<GitCache>| -> Result<Sources, String> { Err("Couldn't read settings, try again".into()) };
        let r = run_clean(&c, &unreadable, &AtomicBool::new(false), false, &|_| {});
```

In `stopping_mid_clean_starts_no_further_item`, replace the `now` closure and the call with:

```rust
        let now = |_: &Arc<GitCache>| -> Result<Sources, String> {
            if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                stop.store(true, Ordering::SeqCst);
            }
            Ok(projects())
        };
        let r = run_clean(&c, &now, &stop, false, &|_| {});
```

Afterwards `grep -n "run_clean_live\|&none()," src/clean.rs` must print nothing.

Append these tests to the module:

```rust
    #[test]
    fn kind_without_a_source_is_skipped() {
        let (_t, root) = tmp();
        let p = project(&root);
        let mut c = scan(&root);
        c[0].kind = CandidateKind::Cache;
        let r = run(&c, false, &|_| {});
        assert_eq!(r[0].outcome, CleanOutcome::Skipped { reason: "Sweep can't clean this kind of item".into() });
        assert!(p.join("node_modules/a.bin").exists());
    }

    /// The scanned project folder plus a cache row (cleaned by a fake source
    /// that frees nothing), the cache listed first by the caller.
    fn project_and_cache(root: &Path) -> Vec<Candidate> {
        project(root);
        let mut cands = scan(root);
        let mut cache = cands[0].clone();
        cache.id = "cache:x".into();
        cache.kind = CandidateKind::Cache;
        cands.insert(0, cache);
        cands
    }

    fn with_fake_cache() -> Sources {
        let mut s = projects();
        s.push(Box::new(FakeSource::new(CandidateKind::Cache, vec![])));
        s
    }

    #[test]
    fn parallel_kinds_are_cleaned_before_sequential_ones() {
        let (_t, root) = tmp();
        let cands = project_and_cache(&root);
        let srcs = |_: &Arc<GitCache>| -> Result<Sources, String> { Ok(with_fake_cache()) };
        let order = Mutex::new(Vec::new());
        let out = run_clean(&cands, &srcs, &AtomicBool::new(false), true, &|r| {
            order.lock().unwrap().push(r.id.clone())
        });
        assert_eq!(order.into_inner().unwrap(), vec![cands[1].id.clone(), "cache:x".to_string()]);
        assert!(matches!(out[0].outcome, CleanOutcome::DryRun { .. }));
        assert_eq!(out[1].outcome, CleanOutcome::Freed { bytes: 0 });
    }

    #[test]
    fn stop_also_skips_items_cleaned_one_at_a_time() {
        // Stop is pressed while the project folder is being cleaned: the
        // cache after it never starts.
        let (_t, root) = tmp();
        let cands = project_and_cache(&root);
        let stop = AtomicBool::new(false);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let srcs = |_: &Arc<GitCache>| -> Result<Sources, String> {
            calls.fetch_add(1, Ordering::SeqCst);
            stop.store(true, Ordering::SeqCst);
            Ok(with_fake_cache())
        };
        let out = run_clean(&cands, &srcs, &stop, true, &|_| {});
        assert!(matches!(out[0].outcome, CleanOutcome::DryRun { .. }), "{:?}", out[0].outcome);
        assert_eq!(out[1].outcome, CleanOutcome::Skipped { reason: STOPPED.into() });
        assert_eq!(calls.load(Ordering::SeqCst), 1, "the stopped cache read no settings");
    }

    #[test]
    fn every_item_of_one_clean_shares_one_git_cache() {
        let (_t, root) = tmp();
        for p in ["p1", "p2"] {
            write(&root.join(p).join("package.json"), 2);
            write(&root.join(p).join("node_modules/a.bin"), 10);
        }
        let c = scan(&root);
        let seen = Mutex::new(Vec::new());
        let srcs = |g: &Arc<GitCache>| -> Result<Sources, String> {
            seen.lock().unwrap().push(Arc::as_ptr(g) as usize);
            Ok(projects())
        };
        run_clean(&c, &srcs, &AtomicBool::new(false), true, &|_| {});
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0], seen[1]);
    }
```

- [ ] **Step 6: Update `src-tauri/src/clean_cmds.rs`**

Imports: replace `use crate::sources::project::{norm, SkipSet};` with the lines below, and **move** `use std::path::PathBuf;` from the top of the file into the `tests` module (after this step only the tests use it; left at the top it is an unused import and fails clippy):

```rust
use crate::git::GitCache;
use crate::sources::{self, Sources};
```

Replace `AppState::skip_now` with:

```rust
    /// The sources, built from the settings as stored right now; unreadable
    /// settings are an error. `git` is shared by every item of one clean.
    fn sources_now(&self, git: &Arc<GitCache>) -> Result<Sources, String> {
        let s = self.settings()?;
        Ok(sources::standard(&s, git.clone()))
    }
```

In `AppState::results`, replace everything from `// Without the exclusions, excluded rows would show as eligible.` to the end of the `for` loop (the `skip` built from `SkipSet::standard` and the `norm`-based check) with:

```rust
        // Without the exclusions, excluded rows would show as eligible. Each
        // source judges its own rows with the same rules its clean re-checks.
        let settings = self.settings()?;
        let srcs = sources::standard(&settings, Arc::default());
        for c in r.candidates.iter_mut() {
            if !c.eligible {
                continue;
            }
            // A kind no source owns can't be checked: refused.
            let excluded = sources::source_for(&srcs, c.kind).is_none_or(|s| s.excluded_now(c));
            if excluded {
                c.eligible = false;
                c.pre_ticked = false;
                c.tick_reason = None;
                c.reason = Some("Excluded by you".into());
            }
        }
        Ok(Some(r))
```

In `scan_start`, replace the `let input = ScanInput { … };` (inside the spawned thread) with:

```rust
        let input = ScanInput {
            scan_id: scan_id.clone(),
            now: now_secs(),
            age_days: settings.age_days,
            sources: sources::standard(&settings, Arc::default()),
        };
```

In `clean`, inside `spawn_blocking`, replace only the call `clean::run_clean_live(&cands, &|| st.skip_now(), &stop, dry, &|r| {` with the line below. The callback body (`history.record`, the `notes` push, `st.clean_item_done()`, the `clean-progress` emit), the stop flag, `CleanResponse { results, notes }`, the stored-results update, `clean-done` and `close_after_clean` all stay as they are:

```rust
        let results = clean::run_clean(&cands, &|git: &Arc<GitCache>| st.sources_now(git), &stop, dry, &|r| {
```

(`run_clean` makes the clean's one `Arc<GitCache>` itself and hands it to every `sources_now` call.)

In its `tests` module, add:

```rust
    use crate::sources::project::SkipSet;
    use crate::sources::projects_only;
    use std::path::PathBuf;
```

and change the `scan` helper's input to:

```rust
        let input = ScanInput {
            scan_id: "s1".into(),
            now: now_secs(),
            age_days: 30,
            sources: projects_only(roots, SkipSet::new(Vec::<PathBuf>::new(), &[], None)),
        };
```

In `nested_roots_candidate_can_be_cleaned`, replace the lines building `skip` and calling `clean::run_clean` with:

```rust
        let srcs = |_: &Arc<GitCache>| -> Result<Sources, String> {
            Ok(projects_only(vec![], SkipSet::new(Vec::<PathBuf>::new(), &[], None)))
        };
        let out = clean::run_clean(&cands, &srcs, &AtomicBool::new(false), true, &|_| {});
```

Replace `item_exclusions_are_read_from_the_store_each_time` (it calls `skip_now` and `norm`) with:

```rust
    #[test]
    fn item_exclusions_are_read_from_the_store_each_time() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/x.bin"), 10);
        let r = scan(vec![root.clone()]);
        let c = r.candidates[0].clone();
        let (s, st) = state_with(r);
        let git = Arc::new(GitCache::default());
        let excluded = |st: &AppState| {
            let srcs = st.sources_now(&git).unwrap();
            sources::source_for(&srcs, c.kind).unwrap().excluded_now(&c)
        };
        assert!(!excluded(&st));
        let settings =
            Settings { path_exclusions: vec![root.to_string_lossy().into_owned()], ..Settings::default() };
        st.store.save_settings(&settings).unwrap();
        assert!(excluded(&st));
        // Unreadable settings: an error, never "no exclusions".
        std::fs::remove_file(s.path().join("settings.json")).unwrap();
        std::fs::create_dir(s.path().join("settings.json")).unwrap();
        assert!(st.sources_now(&git).is_err());
    }
```

Keep every other test unchanged: `blocks_close` (`closing_is_blocked_only_while_cleaning`), `request_stop`/`close_after_clean`, `status`, `claim_clean` and `HistoryLog` tests don't touch sources.

- [ ] **Step 7: Run everything**

Run: `cargo test` then `cargo clippy --all-targets -- -D warnings`
Expected: every step-1 test passes, plus `a_folder_two_sources_report_is_listed_once`, `a_candidate_inside_another_of_any_kind_is_dropped`, `kind_without_a_source_is_skipped`, `parallel_kinds_are_cleaned_before_sequential_ones`, `stop_also_skips_items_cleaned_one_at_a_time`, `every_item_of_one_clean_shares_one_git_cache` (step 1's `exclusion_added_mid_clean_is_honoured`, `unreadable_exclusions_skip_the_item`, `stopping_mid_clean_starts_no_further_item`, `item_exclusions_are_read_from_the_store_each_time` and `project_inside_a_repo_with_no_commits_says_so` pass in their ported form). Fix any unused import the compiler reports in `sweep.rs`, `clean.rs` and `clean_cmds.rs` (e.g. `fs` in `sweep.rs`/`clean.rs`, `norm`). `FakeSource` and `projects_only` are `#[cfg(test)]`, so they need no dead-code marker.

- [ ] **Step 8: Commit**

```bash
git add src-tauri/src
git commit -m "refactor: Source trait; project folders become ProjectSource"
```

---

### Task 4: Finding and running tool commands

**Files:** Modify `src-tauri/src/proc.rs`.

- [ ] **Step 1: Write the failing tests** (append to the `tests` module in `proc.rs`; today it has only `use super::*;` and `NO_ARGS`)

```rust
    use crate::testutil::{tmp, with_env, write};
    use std::fs;
    use std::os::windows::ffi::OsStringExt;

    #[test]
    fn which_searches_each_folder_for_exe_cmd_bat_and_skips_relative_entries() {
        let (_t, root) = tmp();
        let (a, b) = (root.join("a"), root.join("b"));
        write(&a.join("tool.cmd"), 1);
        write(&a.join("both.cmd"), 1);
        write(&a.join("both.exe"), 1);
        write(&b.join("tool.exe"), 1);
        write(&b.join("other.bat"), 1);
        let path = std::env::join_paths([PathBuf::from("rel"), a.clone(), b.clone()]).unwrap();
        assert_eq!(which_in("tool", &path), Some(a.join("tool.cmd")), "first folder wins");
        assert_eq!(which_in("both", &path), Some(a.join("both.exe")), ".exe before .cmd");
        assert_eq!(which_in("other", &path), Some(b.join("other.bat")));
        assert_eq!(which_in("missing", &path), None);
        let b_first = std::env::join_paths([b.clone(), a.clone()]).unwrap();
        assert_eq!(which_in("tool", &b_first), Some(b.join("tool.exe")));
    }

    #[test]
    fn path_entries_inside_projects_are_never_searched() {
        // `npm run tauri dev` puts `<repo>\node_modules\.bin` first on PATH;
        // an activated venv puts `.venv\Scripts` first. Both are repo content.
        let (_t, root) = tmp();
        let bin = root.join("p").join("node_modules").join(".bin");
        let venv = root.join("q").join(".venv").join("Scripts");
        let venv2 = root.join("r").join("venv").join("Scripts");
        let sys = root.join("sys");
        for d in [&bin, &venv, &venv2, &sys] {
            write(&d.join("npm.cmd"), 1);
        }
        let path = std::env::join_paths([bin, venv, venv2, sys.clone()]).unwrap();
        assert_eq!(which_in("npm", &path), Some(sys.join("npm.cmd")));
    }

    #[test]
    fn a_lookup_error_counts_as_present() {
        // Fail closed: an error other than "not found" must never read as
        // "not installed" (which would let a cache be deleted by hand).
        let nf = std::io::Error::from(std::io::ErrorKind::NotFound);
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(!present(Err(nf)));
        assert!(present(Err(denied)));
    }

    #[test]
    fn cmd_shim_runs_with_spaced_args_in_the_given_folder() {
        let (_t, root) = tmp();
        let shim = root.join("shim.cmd");
        fs::write(&shim, "@echo [%~1] & cd\r\n").unwrap();
        let o = SystemTools.run(&shim, &["a b".to_string()], &root, &[], &[]).unwrap();
        assert_eq!(o.code, Some(0));
        let out = String::from_utf8_lossy(&o.stdout).to_lowercase();
        assert!(out.contains("[a b]"), "{out}");
        assert!(out.contains(&root.to_string_lossy().to_lowercase()), "cwd: {out}");
    }

    #[test]
    fn system_tools_find_uses_path() {
        // cmd.exe is always on PATH on Windows.
        let found = SystemTools.find("cmd").expect("cmd on PATH");
        assert!(found.is_absolute());
        assert!(SystemTools.find("sweep-no-such-tool-xyz").is_none());
    }

    #[test]
    fn prefixes_match_in_any_case_and_odd_names_refuse() {
        let v = |names: &[&str]| names.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            names_with_prefixes(v(&["NODE_OPTIONS", "npm_CONFIG_cache", "PATH", "NODEJS"]), &["NODE_", "npm_config_"]),
            Ok(vec!["NODE_OPTIONS".to_string(), "npm_CONFIG_cache".to_string()])
        );
        assert_eq!(names_with_prefixes(v(&["PATH"]), &[]), Ok(vec![]));
        // A matching name that isn't valid Unicode can't be removed by name.
        let odd = |head: &str| {
            let mut w: Vec<u16> = head.encode_utf16().collect();
            w.push(0xD800);
            OsString::from_wide(&w)
        };
        assert!(names_with_prefixes(vec![odd("NODE_")], &["NODE_"]).is_err());
        assert_eq!(names_with_prefixes(vec![odd("OTHER_")], &["NODE_"]), Ok(vec![]));
    }

    #[test]
    fn tools_lose_inherited_variables_by_prefix() {
        let (_t, root) = tmp();
        let shim = root.join("shim.cmd");
        fs::write(&shim, "@echo [%SWEEP_PFX_GONE%][%SWEEP_SET%]\r\n").unwrap();
        // Set in lower case, removed by an upper-case prefix.
        let o = with_env("sweep_pfx_gone", "present", || {
            SystemTools.run(&shim, &[], &root, &[("SWEEP_SET", "v")], &["SWEEP_PFX_"])
        })
        .unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(out.contains("[][v]"), "{out}");
    }
```

(`with_env` takes the environment write lock; `SystemTools::run` takes the read side only on other threads, so this doesn't deadlock.)

- [ ] **Step 2: Run to see them fail**

Run: `cargo test proc::tests`
Expected: compile errors (`which_in`, `names_with_prefixes`, `SystemTools` not found).

- [ ] **Step 3: Implement** (add to `proc.rs` above the tests; change the imports at the top to `use std::ffi::{OsStr, OsString};` and `use std::path::{Path, PathBuf};`)

```rust
/// How long a cache-cleaning tool may run (spec: clean commands, 15 min).
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// Find `name` on `PATH` the way a command prompt would run it: in each
/// folder in turn, `name.exe`, then `name.cmd`, then `name.bat` (npm, pnpm
/// and yarn install `.cmd` shims). Relative `PATH` entries are skipped (they
/// would resolve against the working folder), and so are entries inside a
/// project (`inside_a_project`).
pub fn which(name: &str) -> Option<PathBuf> {
    which_in(name, &std::env::var_os("PATH")?)
}

pub fn which_in(name: &str, path_var: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path_var)
        .filter(|d| d.is_absolute() && !inside_a_project(d))
        .flat_map(|d| ["exe", "cmd", "bat"].map(|ext| d.join(format!("{name}.{ext}"))))
        .find(|p| present(std::fs::metadata(p).map(|m| m.is_file())))
}

/// A `PATH` entry that is repository content: a `node_modules` folder
/// (`npm run` puts `node_modules\.bin` first) or a virtualenv (`.venv`,
/// `venv`). A tool found there could be a project's own script.
fn inside_a_project(dir: &Path) -> bool {
    dir.components().any(|c| {
        let n = c.as_os_str().to_string_lossy();
        ["node_modules", ".venv", "venv"].iter().any(|x| n.eq_ignore_ascii_case(x))
    })
}

/// Is there a program here? Only "not found" means no: any other error
/// counts as present, so the clean fails instead of deleting by hand.
fn present(file: std::io::Result<bool>) -> bool {
    match file {
        Ok(is_file) => is_file,
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// The names among `vars` that start with any of `prefixes`, compared
/// ASCII case-insensitively (Windows compares variable names that way).
/// Like `git.rs` with `GIT_*`: a whole family is removed, not a hand-written
/// list, so a variable nobody thought of can't reach the tool. A matching
/// name that isn't valid Unicode can't be removed by name: `Err`.
pub fn names_with_prefixes(
    vars: impl IntoIterator<Item = OsString>,
    prefixes: &[&str],
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for k in vars {
        let hit = {
            let name = k.to_string_lossy();
            prefixes
                .iter()
                .any(|p| name.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p)))
        };
        if !hit {
            continue;
        }
        match k.into_string() {
            Ok(s) => out.push(s),
            Err(k) => return Err(format!("can't clear environment variable {}", k.to_string_lossy())),
        }
    }
    Ok(out)
}

/// Finding and running the tools that clean caches. A trait so tests can
/// stand in for npm, pnpm, yarn, pip and dotnet.
pub trait Tools: Send + Sync {
    fn find(&self, name: &str) -> Option<PathBuf>;
    /// Run `program` (a path from `find`) in `cwd` with `TOOL_TIMEOUT`, no
    /// console window, every inherited variable starting with one of
    /// `remove_prefixes` removed, then `env` set.
    fn run(
        &self,
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(&str, &str)],
        remove_prefixes: &[&str],
    ) -> Result<Output, ProcError>;
}

pub struct SystemTools;

impl Tools for SystemTools {
    fn find(&self, name: &str) -> Option<PathBuf> {
        which(name)
    }

    fn run(
        &self,
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(&str, &str)],
        remove_prefixes: &[&str],
    ) -> Result<Output, ProcError> {
        // std (Rust >= 1.77) runs `.cmd`/`.bat` as `cmd.exe /e:ON /v:OFF /d /c`
        // (`/d`: no registry AutoRun) with escaped arguments, and refuses
        // arguments it can't escape safely.
        let Some(p) = program.to_str() else {
            return Err(ProcError::Io(io::Error::other("program path is not valid Unicode")));
        };
        #[cfg(test)]
        let _env = crate::testutil::env_read_guard();
        let names = names_with_prefixes(std::env::vars_os().map(|(k, _)| k), remove_prefixes)
            .map_err(|e| ProcError::Io(io::Error::other(e)))?;
        let remove: Vec<&str> = names.iter().map(String::as_str).collect();
        // `run` removes first, then sets `env`: a pin like `NUGET_PACKAGES`
        // survives the `NUGET_` family being cleared.
        run(p, args, Some(cwd), env, &remove, TOOL_TIMEOUT)
    }
}
```

- [ ] **Step 4: Run the tests**

Run: `cargo test proc::tests`, then `cargo test` and `cargo clippy --all-targets -- -D warnings`
Expected: all pass. `which`, `which_in`, `names_with_prefixes`, `Tools`, `SystemTools` and `TOOL_TIMEOUT` are used only by tests until Task 8: mark what clippy names (Conventions).

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/proc.rs
git commit -m "feat(proc): find .exe/.cmd/.bat tools on PATH; clear variable families; Tools trait"
```

---

### Task 5: Which programs are running

**Files:** Create `src-tauri/src/running.rs`; modify `src-tauri/src/lib.rs` (`mod running;` after `mod rules;`).

- [ ] **Step 1: Write the failing test** (create `running.rs` with only the test module, so it fails on the missing items)

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_lists_this_test_process_with_its_command_line() {
        let me = std::env::current_exe().unwrap();
        let name = me.file_name().unwrap().to_string_lossy().to_lowercase();
        let list = SystemProcesses.snapshot().unwrap();
        let mine = list.iter().find(|p| p.name == name).expect("own process listed");
        assert!(mine.cmd.is_some(), "own command line readable");
    }
}
```

- [ ] **Step 2: Run to see it fail**

Run: `cargo test running::tests`
Expected: compile errors (`SystemProcesses` not found).

- [ ] **Step 3: Implement** (top of `running.rs`)

```rust
//! Which programs are running. Cargo's and Gradle's caches must not be
//! deleted while those tools may be using them.

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Clone, Debug)]
pub struct ProcInfo {
    /// Lowercase executable name, e.g. `cargo.exe`.
    pub name: String,
    /// The command line, or `None` when it can't be read (an elevated or
    /// another user's process).
    pub cmd: Option<String>,
}

pub trait Processes: Send + Sync {
    /// Every running process. `Err` when the list can't be read.
    fn snapshot(&self) -> Result<Vec<ProcInfo>, String>;
}

pub struct SystemProcesses;

impl Processes for SystemProcesses {
    fn snapshot(&self) -> Result<Vec<ProcInfo>, String> {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::new().with_cmd(UpdateKind::Always),
        );
        let list: Vec<ProcInfo> = sys
            .processes()
            .values()
            .map(|p| ProcInfo {
                name: p.name().to_string_lossy().to_lowercase(),
                cmd: (!p.cmd().is_empty()).then(|| {
                    p.cmd().iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ")
                }),
            })
            .collect();
        // A real system always has processes: an empty list wasn't read.
        if list.is_empty() {
            return Err("Can't list running programs".into());
        }
        Ok(list)
    }
}
```

Add `mod running;` to `src-tauri/src/lib.rs` (alphabetical, after `mod rules;`).

- [ ] **Step 4: Run the test**

Run: `cargo test running::tests`, then `cargo clippy --all-targets -- -D warnings`
Expected: PASS. (`sysinfo` 0.32.1's default features include `system`; in 0.32 `Process::name()` is `&OsStr`, `cmd()` is `&[OsString]` and `ProcessRefreshKind::new()` exists. If the compiler says `System` isn't found, add `features = ["system"]` to the `sysinfo` line in `Cargo.toml`.) `SystemProcesses` and `Processes` are used only by tests until Task 8: mark what clippy names (Conventions).

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/running.rs src-tauri/src/lib.rs
git commit -m "feat: running-process snapshot for busy-tool checks"
```

---

### Task 6: Cache table, locations, busy and tick rules

Pure rules first, so they are tested without the filesystem. Nothing outside tests uses `caches` until Task 8 registers it: declare it as `#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8` followed by `pub mod caches;` (Conventions), so clippy stays clean.

**Files:** Create `src-tauri/src/sources/caches.rs`; modify `src-tauri/src/sources/mod.rs` (`pub mod caches;`), `src-tauri/src/defaults.rs`, `src-tauri/src/platform/win.rs` (`windows_dir`), `src-tauri/Cargo.toml` (one `windows` feature).

- [ ] **Step 1: Write the failing tests** (create `caches.rs` with this test module at the bottom; add the marked `pub mod caches;` above `pub mod project;` in `sources/mod.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::defaults;
    use crate::git::GitBadge;
    use crate::model::{Candidate, CandidateKind};

    fn env(local: &str, profile: &str) -> CacheEnv {
        CacheEnv {
            local_app_data: Some(PathBuf::from(local)),
            user_profile: Some(PathBuf::from(profile)),
            system_root: Some(PathBuf::from(r"C:\Windows")),
        }
    }

    #[test]
    fn every_location_comes_from_the_environment() {
        let e = env(r"C:\L", r"C:\U");
        let got: Vec<(&str, PathBuf)> = CACHES.iter().map(|s| (s.key, location(s, &e).unwrap())).collect();
        let want: Vec<(&str, PathBuf)> = [
            ("npm", r"C:\L\npm-cache"),
            ("pnpm", r"C:\L\pnpm\store"),
            ("yarn", r"C:\L\Yarn\Cache"),
            ("cargo-registry-cache", r"C:\U\.cargo\registry\cache"),
            ("cargo-registry-src", r"C:\U\.cargo\registry\src"),
            ("cargo-git-checkouts", r"C:\U\.cargo\git\checkouts"),
            ("gradle", r"C:\U\.gradle\caches"),
            ("pip", r"C:\L\pip\Cache"),
            ("nuget", r"C:\U\.nuget\packages"),
        ]
        .into_iter()
        .map(|(k, p)| (k, PathBuf::from(p)))
        .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn unset_relative_root_or_dotted_bases_give_no_location() {
        let npm = &CACHES[0];
        assert_eq!(npm.key, "npm");
        assert_eq!(location(npm, &CacheEnv::default()), None);
        // (`C:\a\.\b` needs no case: `components()` drops the `.`, and it names `C:\a\b` anyway.)
        // Relative, drive-relative, a drive root, `..`, and anything that
        // isn't a plain local drive path (network shares, `\\?\`, `\\.\`).
        for bad in [
            r"rel\x",
            r"\L",
            r"C:\",
            "C:",
            r"C:\a\..\b",
            r"\\srv\share\L",
            r"\\?\C:\L",
            r"\\?\UNC\srv\share\L",
            r"\\.\C:\L",
        ] {
            assert_eq!(location(npm, &env(bad, r"C:\U")), None, "{bad}");
        }
        assert!(usable_base(Path::new(r"C:\Windows")));
        assert!(!usable_base(Path::new(r"\\srv\share\Windows")));
    }

    #[test]
    fn env_is_read_from_localappdata_and_userprofile() {
        let e = CacheEnv::from_vars(|k| match k {
            "LOCALAPPDATA" => Some(r"C:\L".into()),
            "USERPROFILE" => Some(r"C:\U".into()),
            "SystemRoot" => Some(r"C:\Windows".into()),
            _ => None,
        });
        assert_eq!(e.local_app_data, Some(PathBuf::from(r"C:\L")));
        assert_eq!(e.user_profile, Some(PathBuf::from(r"C:\U")));
        assert_eq!(e.system_root, Some(PathBuf::from(r"C:\Windows")));
    }

    #[test]
    fn ids_map_back_to_their_cache() {
        for s in CACHES {
            assert_eq!(spec_for_id(&id_of(s)).map(|x| x.key), Some(s.key));
        }
        assert!(spec_for_id("cache:nope").is_none());
        assert!(spec_for_id(r"C:\p\node_modules").is_none());
    }

    fn p(name: &str, cmd: Option<&str>) -> ProcInfo {
        ProcInfo { name: name.into(), cmd: cmd.map(String::from) }
    }

    #[test]
    fn cargo_and_gradle_wait_for_their_tools() {
        let ok = |v: Vec<ProcInfo>| -> Result<Vec<ProcInfo>, String> { Ok(v) };
        let none = ok(vec![p("explorer.exe", Some("explorer"))]);
        assert_eq!(busy_reason(Busy::Cargo, &none), None);
        assert_eq!(busy_reason(Busy::Gradle, &none), None);
        for cargo in ["cargo.exe", "rustc.exe", "cargo-watch.exe"] {
            assert_eq!(busy_reason(Busy::Cargo, &ok(vec![p(cargo, None)])), Some("Cargo or rustc is running"));
        }
        assert_eq!(busy_reason(Busy::Gradle, &ok(vec![p("cargo.exe", None)])), None);
        let daemon = ok(vec![p("java.exe", Some("java -cp x org.gradle.launcher.daemon.bootstrap.GradleDaemon 8.10"))]);
        assert_eq!(busy_reason(Busy::Gradle, &daemon), Some("A Gradle daemon is running"));
        assert_eq!(busy_reason(Busy::Gradle, &ok(vec![p("java.exe", None)])), Some("A Gradle daemon is running"), "unreadable java counts");
        assert_eq!(busy_reason(Busy::Gradle, &ok(vec![p("javaw.exe", Some("javaw -jar app.jar"))])), None);
        let unknown: Result<Vec<ProcInfo>, String> = Err("no".into());
        assert_eq!(busy_reason(Busy::Cargo, &unknown), Some("Can't check which programs are running"));
        assert_eq!(busy_reason(Busy::Gradle, &unknown), Some("Can't check which programs are running"));
        assert_eq!(busy_reason(Busy::Never, &unknown), None);
    }

    fn measured(key: &str, size: Option<u64>) -> Candidate {
        Candidate {
            id: format!("cache:{key}"),
            kind: CandidateKind::Cache,
            path: String::new(),
            folder: key.into(),
            project: GROUP.into(),
            size,
            badge: GitBadge::NotApplicable,
            last_touched: None,
            eligible: true,
            reason: None,
            note: None,
            pre_ticked: false,
            tick_reason: None,
            canonical: String::new(),
        }
    }

    #[test]
    fn big_caches_start_ticked_except_the_pnpm_store() {
        let t = |c: &Candidate| defaults::tick_decision(c, 0, 30);
        assert_eq!(t(&measured("npm", Some(PRETICK_BYTES + 1))), Ok(()));
        assert_eq!(t(&measured("gradle", Some(PRETICK_BYTES * 20))), Ok(()));
        assert_eq!(t(&measured("npm", Some(PRETICK_BYTES))), Err("Under 1 GB".into()));
        assert_eq!(t(&measured("npm", None)), Err("Not measured yet".into()));
        assert!(t(&measured("pnpm", Some(PRETICK_BYTES * 10))).unwrap_err().contains("whole store"));
        assert!(t(&measured("nope", Some(PRETICK_BYTES * 10))).is_err());
        let mut off = measured("npm", Some(PRETICK_BYTES * 10));
        off.eligible = false;
        off.reason = Some("Cargo or rustc is running".into());
        assert_eq!(t(&off), Err("Cargo or rustc is running".into()));
    }
}
```

- [ ] **Step 2: Run to see them fail**

Run: `cargo test caches::tests`
Expected: compile errors (`CacheEnv`, `CACHES`, `location`… not found).

- [ ] **Step 3: Implement the rules** (top of `caches.rs`)

```rust
//! Global package-manager caches at fixed locations under `%LOCALAPPDATA%`
//! and `%USERPROFILE%`. These sit in tool areas the project walker never
//! enters; a cache is allowed there only at its exact table location,
//! recomputed from the environment at clean time, never by a looser rule.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf, Prefix};

use crate::model::Candidate;
use crate::running::ProcInfo;

/// Caches bigger than this start ticked (shown as "1.0 GB").
pub const PRETICK_BYTES: u64 = 1 << 30;
/// The group every cache row is shown under.
pub const GROUP: &str = "Global caches";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Base {
    LocalAppData,
    UserProfile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Busy {
    Never,
    Cargo,
    Gradle,
}

/// How a tool is told which folder to clean, so it can only act on the
/// folder the user confirmed.
#[derive(Clone, Copy, Debug)]
enum Pin {
    /// `<flag> <path>` appended to the arguments.
    Arg(&'static str),
    /// `<var>=<path>` in the tool's environment.
    Env(&'static str),
}

struct Tool {
    program: &'static str,
    args: &'static [&'static str],
    pin: Pin,
    /// Families of inherited variables (prefixes) removed before the tool
    /// runs: anything in them could load code or swap config (Decision 19).
    remove_prefixes: &'static [&'static str],
    extra_env: &'static [(&'static str, &'static str)],
    /// Variable naming the tool's per-user config file, pointed at a file
    /// that doesn't exist (npm, pnpm): `~\.npmrc` sits in the home folder's
    /// working tree. Yarn gets `--no-default-rc` in `args` instead.
    no_user_config: Option<&'static str>,
}

pub struct CacheSpec {
    pub key: &'static str,
    pub label: &'static str,
    base: Base,
    tail: &'static [&'static str],
    /// `None`: Sweep deletes the folder itself.
    tool: Option<Tool>,
    /// With a tool: delete the folder by hand when the tool isn't installed.
    fallback_delete: bool,
    busy: Busy,
    /// The tool keeps its own git clones inside (Cargo checkouts).
    git_inside_ok: bool,
    /// May start ticked when big.
    pre_tick: bool,
}

/// Node tools (npm, pnpm, Yarn, and corepack when it is the shim): code
/// (`NODE_OPTIONS=--require ...`), config (`npm_config_*`, `YARN_*`, incl.
/// Yarn's `YARN_YARN_PATH`) and corepack's own switches.
const NODE_VARS: &[&str] = &["NODE_", "npm_config_", "PNPM_", "YARN_", "COREPACK_"];
/// Set for every Node tool after `NODE_VARS` is cleared: a corepack shim
/// never downloads a package manager mid-clean.
const NODE_SET: &[(&str, &str)] = &[("COREPACK_ENABLE_NETWORK", "0")];
/// pip and the Python it runs on (`PYTHONPATH`, `PYTHONHOME`, `PYTHONSTARTUP`...).
const PIP_VARS: &[&str] = &["PIP_", "PYTHON"];
/// The dotnet host, the runtime, the SDK and NuGet (`DOTNET_STARTUP_HOOKS`,
/// `DOTNET_ADDITIONAL_DEPS`, `COMPlus_*` = old spelling of every `DOTNET_*`
/// runtime switch, `CORECLR_PROFILER_PATH` = a native DLL loaded into the
/// process, `COREHOST_*`, `NUGET_*`, `MSBuild*`).
const DOTNET_VARS: &[&str] = &["DOTNET_", "COMPLUS_", "CORECLR_", "COREHOST_", "NUGET_", "MSBUILD"];

pub const CACHES: &[CacheSpec] = &[
    CacheSpec {
        key: "npm",
        label: "npm cache",
        base: Base::LocalAppData,
        tail: &["npm-cache"],
        tool: Some(Tool {
            program: "npm",
            args: &["cache", "clean", "--force"],
            pin: Pin::Arg("--cache"),
            remove_prefixes: NODE_VARS,
            extra_env: &[("COREPACK_ENABLE_NETWORK", "0"), ("npm_config_update_notifier", "false")],
            no_user_config: Some("npm_config_userconfig"),
        }),
        fallback_delete: true,
        busy: Busy::Never,
        git_inside_ok: false,
        pre_tick: true,
    },
    CacheSpec {
        key: "pnpm",
        label: "pnpm store",
        base: Base::LocalAppData,
        tail: &["pnpm", "store"],
        tool: Some(Tool {
            program: "pnpm",
            args: &["store", "prune"],
            pin: Pin::Arg("--store-dir"),
            remove_prefixes: NODE_VARS,
            extra_env: NODE_SET,
            no_user_config: Some("npm_config_userconfig"),
        }),
        // Live projects hard-link into the store: never deleted wholesale.
        fallback_delete: false,
        busy: Busy::Never,
        git_inside_ok: false,
        pre_tick: false,
    },
    CacheSpec {
        key: "yarn",
        label: "Yarn cache",
        base: Base::LocalAppData,
        tail: &["Yarn", "Cache"],
        tool: Some(Tool {
            program: "yarn",
            // `--no-default-rc`: no `.yarnrc`/`.npmrc` from the profile root
            // (Yarn 1 runs a `yarn-path` named there).
            args: &["--no-default-rc", "cache", "clean"],
            pin: Pin::Arg("--cache-folder"),
            remove_prefixes: NODE_VARS,
            extra_env: NODE_SET,
            no_user_config: None,
        }),
        fallback_delete: true,
        busy: Busy::Never,
        git_inside_ok: false,
        pre_tick: true,
    },
    CacheSpec {
        key: "cargo-registry-cache",
        label: "Cargo registry cache",
        base: Base::UserProfile,
        tail: &[".cargo", "registry", "cache"],
        tool: None,
        fallback_delete: false,
        busy: Busy::Cargo,
        git_inside_ok: false,
        pre_tick: true,
    },
    CacheSpec {
        key: "cargo-registry-src",
        label: "Cargo registry sources",
        base: Base::UserProfile,
        tail: &[".cargo", "registry", "src"],
        tool: None,
        fallback_delete: false,
        busy: Busy::Cargo,
        git_inside_ok: false,
        pre_tick: true,
    },
    CacheSpec {
        key: "cargo-git-checkouts",
        label: "Cargo git checkouts",
        base: Base::UserProfile,
        tail: &[".cargo", "git", "checkouts"],
        tool: None,
        fallback_delete: false,
        busy: Busy::Cargo,
        // Cargo's own clones; it recreates them from `git\db`.
        git_inside_ok: true,
        pre_tick: true,
    },
    CacheSpec {
        key: "gradle",
        label: "Gradle caches",
        base: Base::UserProfile,
        tail: &[".gradle", "caches"],
        tool: None,
        fallback_delete: false,
        busy: Busy::Gradle,
        git_inside_ok: false,
        pre_tick: true,
    },
    CacheSpec {
        key: "pip",
        label: "pip cache",
        base: Base::LocalAppData,
        tail: &["pip", "Cache"],
        tool: Some(Tool {
            program: "pip",
            // `--isolated`: ignore environment variables and per-user config.
            args: &["--isolated", "cache", "purge"],
            pin: Pin::Arg("--cache-dir"),
            remove_prefixes: PIP_VARS,
            extra_env: &[],
            no_user_config: None,
        }),
        fallback_delete: true,
        busy: Busy::Never,
        git_inside_ok: false,
        pre_tick: true,
    },
    CacheSpec {
        key: "nuget",
        label: "NuGet packages",
        base: Base::UserProfile,
        tail: &[".nuget", "packages"],
        tool: Some(Tool {
            program: "dotnet",
            args: &["nuget", "locals", "global-packages", "--clear"],
            pin: Pin::Env("NUGET_PACKAGES"),
            remove_prefixes: DOTNET_VARS,
            extra_env: &[("DOTNET_NOLOGO", "1"), ("DOTNET_CLI_TELEMETRY_OPTOUT", "1")],
            no_user_config: None,
        }),
        fallback_delete: true,
        busy: Busy::Never,
        git_inside_ok: false,
        pre_tick: true,
    },
];

/// The two folders every cache location is built from, and the folder tools
/// run in (the Windows folder, outside every scan root; Decision 19).
#[derive(Clone, Debug, Default)]
pub struct CacheEnv {
    pub local_app_data: Option<PathBuf>,
    pub user_profile: Option<PathBuf>,
    pub system_root: Option<PathBuf>,
}

fn process_var(k: &str) -> Option<OsString> {
    std::env::var_os(k)
}

impl CacheEnv {
    pub fn from_vars(get: impl Fn(&str) -> Option<OsString>) -> Self {
        CacheEnv {
            local_app_data: get("LOCALAPPDATA").map(PathBuf::from),
            user_profile: get("USERPROFILE").map(PathBuf::from),
            system_root: get("SystemRoot").map(PathBuf::from),
        }
    }

    /// The real environment. The tools' working folder comes from the OS
    /// (`GetSystemWindowsDirectoryW`), never from the user-settable
    /// `SystemRoot` variable: its admin-only ACL is what Decision 19 relies on.
    pub fn from_process() -> Self {
        CacheEnv { system_root: crate::platform::windows_dir(), ..Self::from_vars(process_var) }
    }
}

/// A base folder Sweep will build a cache path on, or run a tool in: a
/// plain local drive path (`C:\...`: never a network share, `\\?\` or
/// `\\.\` form), absolute, no `.`/`..`, and not a drive root.
pub(crate) fn usable_base(p: &Path) -> bool {
    let local_drive = matches!(
        p.components().next(),
        Some(Component::Prefix(pre)) if matches!(pre.kind(), Prefix::Disk(_))
    );
    local_drive
        && p.is_absolute()
        && p.parent().is_some()
        && p.components().all(|c| !matches!(c, Component::CurDir | Component::ParentDir))
}

/// Where `spec` lives under `env`; `None` when its base is unset or unusable.
pub fn location(spec: &CacheSpec, env: &CacheEnv) -> Option<PathBuf> {
    let base = match spec.base {
        Base::LocalAppData => env.local_app_data.as_ref(),
        Base::UserProfile => env.user_profile.as_ref(),
    }?;
    if !usable_base(base) {
        return None;
    }
    Some(spec.tail.iter().fold(base.clone(), |p, t| p.join(t)))
}

pub fn id_of(spec: &CacheSpec) -> String {
    format!("cache:{}", spec.key)
}

pub fn spec_for_id(id: &str) -> Option<&'static CacheSpec> {
    let key = id.strip_prefix("cache:")?;
    CACHES.iter().find(|s| s.key == key)
}

fn is_cargo(name: &str) -> bool {
    name == "cargo.exe" || name == "rustc.exe" || name.starts_with("cargo-")
}

fn is_java(name: &str) -> bool {
    name == "java.exe" || name == "javaw.exe"
}

/// Why `busy` rules out touching the cache now. Fails closed: an unreadable
/// process list, or a Java process whose command line can't be read, counts
/// as busy.
fn busy_reason(busy: Busy, procs: &Result<Vec<ProcInfo>, String>) -> Option<&'static str> {
    if busy == Busy::Never {
        return None;
    }
    let Ok(list) = procs else {
        return Some("Can't check which programs are running");
    };
    match busy {
        Busy::Never => None,
        Busy::Cargo => list.iter().any(|p| is_cargo(&p.name)).then_some("Cargo or rustc is running"),
        Busy::Gradle => list
            .iter()
            .any(|p| is_java(&p.name) && p.cmd.as_deref().is_none_or(|c| c.contains("org.gradle.")))
            .then_some("A Gradle daemon is running"),
    }
}

/// Pre-tick rule for a cache row (eligibility already checked by the caller).
pub fn tick_decision(c: &Candidate) -> Result<(), String> {
    let Some(spec) = spec_for_id(&c.id) else {
        return Err("Not a known cache".into());
    };
    if !spec.pre_tick {
        return Err("Pruning frees only what no project uses; the size is the whole store".into());
    }
    match c.size {
        None => Err("Not measured yet".into()),
        Some(s) if s <= PRETICK_BYTES => Err("Under 1 GB".into()),
        Some(_) => Ok(()),
    }
}
```

In `src-tauri/src/defaults.rs`, change `use crate::model::Candidate;` to `use crate::model::{Candidate, CandidateKind};`, delete the now-redundant `use crate::model::CandidateKind;` from its `tests` module, add `use crate::sources::caches;`, and in `tick_decision`, right after the `if !c.eligible { … }` block (before the venv and badge rules, which don't apply to caches), add:

```rust
    if c.kind == CandidateKind::Cache {
        return caches::tick_decision(c);
    }
```

The Windows folder for tools comes from the OS. In `src-tauri/Cargo.toml`, add `"Win32_System_SystemInformation"` to the `windows` features list. In `src-tauri/src/platform/win.rs` (re-exported by `platform/mod.rs`), add:

```rust
/// The system Windows folder (`C:\Windows`), from the OS rather than the
/// user-settable `SystemRoot` variable. `GetSystemWindowsDirectoryW`, not
/// `GetWindowsDirectoryW`: on a terminal server the latter can be a
/// per-user folder. `None` on failure.
pub fn windows_dir() -> Option<std::path::PathBuf> {
    use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
    (n > 0 && n < buf.len()).then(|| std::path::PathBuf::from(OsString::from_wide(&buf[..n])))
}
```

and to its tests (or `caches.rs`'s tests, if `win.rs` has none):

```rust
    #[test]
    fn windows_dir_is_a_plain_local_folder() {
        let d = crate::platform::windows_dir().expect("windows dir");
        assert!(d.is_dir(), "{d:?}");
        assert!(crate::sources::caches::usable_base(&d), "{d:?}");
    }
```

(`usable_base` then needs `pub(crate)`. If the `windows` crate's signature differs, e.g. `GetSystemWindowsDirectoryW(&mut buf)`, fix the call, keep the behaviour.)

- [ ] **Step 4: Run the tests**

Run: `cargo test`
Then `cargo clippy --all-targets -- -D warnings`.
Expected: all pass, no warnings (the `caches` module carries the Task 8 dead-code marker).

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/sources/caches.rs src-tauri/src/sources/mod.rs src-tauri/src/defaults.rs src-tauri/src/platform/win.rs src-tauri/Cargo.toml src-tauri/Cargo.lock
git commit -m "feat(caches): cache table, env-derived locations, busy and tick rules"
```

---

### Task 7: `CacheSource`: detect, re-check and clean

**Files:** Modify `src-tauri/src/sources/caches.rs`.

- [ ] **Step 1: Write the failing scan-side tests** (add to the `tests` module in `caches.rs`)

```rust
    use crate::proc::{Output, ProcError, Tools};
    use crate::running::Processes;
    use crate::sources::project::{SkipSet, WalkStats};
    use crate::sources::{ScanCtx, Source};
    use crate::testutil::{junction, tmp, write, Deny};
    use std::fs;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Debug)]
    struct Call {
        program: PathBuf,
        args: Vec<String>,
        cwd: PathBuf,
        env: Vec<(String, String)>,
        remove_prefixes: Vec<String>,
    }

    type RunFn = dyn Fn(&[String]) -> Result<Output, ProcError> + Send + Sync;

    struct FakeTools {
        installed: Vec<&'static str>,
        run: Box<RunFn>,
        calls: Arc<Mutex<Vec<Call>>>,
    }

    impl Tools for FakeTools {
        fn find(&self, name: &str) -> Option<PathBuf> {
            self.installed.contains(&name).then(|| PathBuf::from(format!(r"C:\fake\{name}.cmd")))
        }
        fn run(&self, program: &Path, args: &[String], cwd: &Path, env: &[(&str, &str)], remove_prefixes: &[&str]) -> Result<Output, ProcError> {
            self.calls.lock().unwrap().push(Call {
                program: program.to_path_buf(),
                args: args.to_vec(),
                cwd: cwd.to_path_buf(),
                env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                remove_prefixes: remove_prefixes.iter().map(|s| s.to_string()).collect(),
            });
            (self.run)(args)
        }
    }

    fn exit(code: i32, stderr: &str) -> Output {
        Output { code: Some(code), stdout: vec![], stderr: stderr.as_bytes().to_vec() }
    }

    /// Tools that are installed and succeed without touching anything.
    fn tools(installed: &[&'static str]) -> (FakeTools, Arc<Mutex<Vec<Call>>>) {
        tools_running(installed, |_| Ok(exit(0, "")))
    }

    fn tools_running(
        installed: &[&'static str],
        run: impl Fn(&[String]) -> Result<Output, ProcError> + Send + Sync + 'static,
    ) -> (FakeTools, Arc<Mutex<Vec<Call>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (FakeTools { installed: installed.to_vec(), run: Box::new(run), calls: calls.clone() }, calls)
    }

    const ALL_TOOLS: &[&str] = &["npm", "pnpm", "yarn", "pip", "dotnet"];

    struct FakeProcs(Result<Vec<ProcInfo>, String>);
    impl Processes for FakeProcs {
        fn snapshot(&self) -> Result<Vec<ProcInfo>, String> {
            self.0.clone()
        }
    }

    fn quiet() -> Result<Vec<ProcInfo>, String> {
        Ok(vec![p("explorer.exe", Some("explorer"))])
    }

    /// Caches under `root`; tools run in `root\sys`, which exists (the
    /// working folder must resolve to a local folder).
    fn temp_env(root: &Path) -> CacheEnv {
        fs::create_dir_all(root.join("sys")).unwrap();
        CacheEnv {
            local_app_data: Some(root.join("Local")),
            user_profile: Some(root.join("me")),
            system_root: Some(root.join("sys")),
        }
    }

    fn source_with(env: &CacheEnv, user: SkipSet, tools: FakeTools, procs: Result<Vec<ProcInfo>, String>) -> CacheSource {
        CacheSource::new(env.clone(), user, Box::new(tools), Box::new(FakeProcs(procs)))
    }

    fn source(env: &CacheEnv, tools: FakeTools, procs: Result<Vec<ProcInfo>, String>) -> CacheSource {
        source_with(env, SkipSet::user_only(&[], &[]), tools, procs)
    }

    fn detect(src: &CacheSource) -> Vec<Candidate> {
        let (stats, cancel) = (WalkStats::default(), AtomicBool::new(false));
        let ctx = ScanCtx { now: 0, age_days: 30, cancel: &cancel, stats: &stats };
        let out = Mutex::new(Vec::new());
        src.detect(&ctx, &|c| out.lock().unwrap().push(c));
        let mut v = out.into_inner().unwrap();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }

    fn row<'a>(v: &'a [Candidate], key: &str) -> &'a Candidate {
        v.iter().find(|c| c.id == format!("cache:{key}")).unwrap_or_else(|| panic!("no {key} row"))
    }

    #[test]
    fn reports_existing_caches_only_with_stable_ids() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/_cacache/a"), 10);
        write(&root.join("me/.cargo/registry/cache/b"), 10);
        let v = detect(&source(&e, tools(ALL_TOOLS).0, quiet()));
        let ids: Vec<&str> = v.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["cache:cargo-registry-cache", "cache:npm"]);
        let npm = row(&v, "npm");
        assert_eq!(npm.kind, CandidateKind::Cache);
        assert_eq!(npm.path, root.join("Local").join("npm-cache").to_string_lossy());
        assert_eq!((npm.folder.as_str(), npm.project.as_str()), ("npm cache", GROUP));
        assert_eq!(npm.badge, GitBadge::NotApplicable);
        assert!(npm.eligible, "{:?}", npm.reason);
        assert_eq!(npm.note.as_deref(), Some("Cleaned with npm cache clean --force"));
        assert!(!npm.canonical.is_empty());
        assert!(!npm.pre_ticked);
        assert_eq!(npm.tick_reason.as_deref(), Some("Not measured yet"));
        assert_eq!(row(&v, "cargo-registry-cache").note, None);
    }

    #[test]
    fn missing_tools_fall_back_or_refuse() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a"), 10);
        write(&root.join("Local/pnpm/store/v3/a"), 10);
        let v = detect(&source(&e, tools(&[]).0, quiet()));
        let npm = row(&v, "npm");
        assert!(npm.eligible);
        assert_eq!(npm.note.as_deref(), Some("npm not found: Sweep deletes the folder"));
        let pnpm = row(&v, "pnpm");
        assert!(!pnpm.eligible);
        assert_eq!(pnpm.reason.as_deref(), Some("pnpm is not installed; Sweep never deletes it by hand"));
    }

    #[test]
    fn links_and_odd_entries_are_refused_not_hidden() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("elsewhere/keep.txt"), 10);
        fs::create_dir_all(root.join("Local")).unwrap();
        junction(&root.join("Local").join("npm-cache"), &root.join("elsewhere"));
        write(&root.join("Local/Yarn/Cache"), 10); // a file, not a folder
        let v = detect(&source(&e, tools(ALL_TOOLS).0, quiet()));
        assert_eq!(row(&v, "npm").reason.as_deref(), Some("Is a link or cloud folder"));
        assert_eq!(row(&v, "yarn").reason.as_deref(), Some("Not a folder"));
        // A refused link row never carries its target as its folder: it
        // can't hide a real row elsewhere (Decision 26).
        assert_eq!(row(&v, "npm").canonical, "");
    }

    #[test]
    fn resolved_network_paths_are_recognised() {
        assert!(on_network(Path::new(r"\\host\share\AppData\Local\npm-cache")));
        assert!(on_network(Path::new("//host/share/x")));
        assert!(!on_network(Path::new(r"C:\Users\me\AppData\Local\npm-cache")));
    }

    #[test]
    fn a_base_folder_behind_a_link_is_refused() {
        let (_t, root) = tmp();
        write(&root.join("realme/.gradle/caches/a"), 10);
        junction(&root.join("linkme"), &root.join("realme"));
        let e = CacheEnv { user_profile: Some(root.join("linkme")), ..CacheEnv::default() };
        let v = detect(&source(&e, tools(ALL_TOOLS).0, quiet()));
        assert_eq!(row(&v, "gradle").reason.as_deref(), Some("Inside a link or cloud folder"));
    }

    #[test]
    fn user_exclusions_refuse_but_tool_areas_do_not() {
        let (_t, root) = tmp();
        // The base sits in an `AppData` folder, a protected area for projects.
        let e = CacheEnv { local_app_data: Some(root.join("me").join("AppData").join("Local")), ..CacheEnv::default() };
        for c in ["npm-cache", "Yarn/Cache", "pip/Cache"] {
            write(&e.local_app_data.as_ref().unwrap().join(c).join("a"), 10);
        }
        let npm_path = e.local_app_data.as_ref().unwrap().join("npm-cache");
        let user = SkipSet::user_only(&[npm_path.display().to_string()], &["yarn".into()]);
        let v = detect(&source_with(&e, user, tools(ALL_TOOLS).0, quiet()));
        assert_eq!(row(&v, "npm").reason.as_deref(), Some("Excluded by you"));
        assert_eq!(row(&v, "yarn").reason.as_deref(), Some("Excluded by you"));
        assert!(row(&v, "pip").eligible, "{:?}", row(&v, "pip").reason);
    }

    #[test]
    fn busy_tools_refuse_their_rows_only() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("me/.cargo/registry/cache/a"), 10);
        write(&root.join("me/.gradle/caches/a"), 10);
        write(&root.join("Local/npm-cache/a"), 10);
        let v = detect(&source(&e, tools(ALL_TOOLS).0, Ok(vec![p("cargo.exe", None)])));
        assert_eq!(row(&v, "cargo-registry-cache").reason.as_deref(), Some("Cargo or rustc is running"));
        assert!(row(&v, "gradle").eligible);
        let v = detect(&source(&e, tools(ALL_TOOLS).0, Err("no".into())));
        assert_eq!(row(&v, "gradle").reason.as_deref(), Some("Can't check which programs are running"));
        assert!(row(&v, "npm").eligible, "only Cargo and Gradle rows depend on the process list");
    }

    #[test]
    fn cancelled_scan_detects_nothing() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a"), 10);
        let src = source(&e, tools(ALL_TOOLS).0, quiet());
        let (stats, cancel) = (WalkStats::default(), AtomicBool::new(true));
        let ctx = ScanCtx { now: 0, age_days: 30, cancel: &cancel, stats: &stats };
        let n = Mutex::new(0);
        src.detect(&ctx, &|_| *n.lock().unwrap() += 1);
        assert_eq!(n.into_inner().unwrap(), 0);
    }

    #[test]
    fn a_repo_or_unreadable_folder_inside_refuses_except_cargo_checkouts() {
        let m = |has_git, unreadable, links| Measured { bytes: 1, pnpm: false, has_git, unreadable, links };
        let spec = |k| spec_for_id(&format!("cache:{k}")).unwrap();
        assert_eq!(refusal(spec("npm"), &m(true, 0, 0)), Some("Contains a git repository"));
        assert_eq!(refusal(spec("cargo-git-checkouts"), &m(true, 0, 0)), None);
        assert_eq!(refusal(spec("cargo-git-checkouts"), &m(false, 1, 0)), Some("Part of it can't be read"));
        assert_eq!(refusal(spec("gradle"), &m(false, 0, 0)), None);
        assert_eq!(refusal(spec("pip"), &m(false, 0, 1)), Some("Contains a link; Sweep won't let a tool clean it"));
        assert_eq!(refusal(spec("nuget"), &m(false, 0, 1)), Some("Contains a link; Sweep won't let a tool clean it"));
        assert_eq!(refusal(spec("gradle"), &m(false, 0, 3)), None, "Sweep's own delete removes links as links");
    }

    #[test]
    fn excluded_now_follows_current_user_exclusions_only() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a"), 10);
        let c = row(&detect(&source(&e, tools(ALL_TOOLS).0, quiet())), "npm").clone();
        assert!(!source(&e, tools(ALL_TOOLS).0, quiet()).excluded_now(&c));
        let user = SkipSet::user_only(&[root.join("Local").display().to_string()], &[]);
        assert!(source_with(&e, user, tools(ALL_TOOLS).0, quiet()).excluded_now(&c));
    }

    #[test]
    fn a_big_cache_is_ticked_once_measured_and_a_refused_one_is_not() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a"), 10);
        let src = source(&e, tools(ALL_TOOLS).0, quiet());
        let mut c = row(&detect(&src), "npm").clone();
        assert!(!c.pre_ticked, "size unknown at detect");
        let big = PRETICK_BYTES * 2;
        c.size = Some(big);
        let m = |has_git| Measured { bytes: big, pnpm: false, has_git, unreadable: 0, links: 0 };
        let mut ok = c.clone();
        assert_eq!(src.after_measure(&mut ok, &m(false), 0, 30), None);
        assert!(ok.pre_ticked);
        assert_eq!(ok.tick_reason, None);
        let mut bad = c.clone();
        assert_eq!(src.after_measure(&mut bad, &m(true), 0, 30), Some("Contains a git repository"));
        assert!(!bad.pre_ticked, "a refusal is never re-ticked here; the caller refuses it");
    }
```

- [ ] **Step 2: Run to see them fail**

Run: `cargo test caches::tests`
Expected: compile errors (`CacheSource`, `refusal` not found).

- [ ] **Step 3: Implement the scan side** (add to `caches.rs` above the tests; extend the imports)

```rust
use std::fs;
use std::io::ErrorKind;
use std::sync::atomic::Ordering;

use crate::defaults;
use crate::delete;
use crate::git::GitBadge;
use crate::model::{CandidateKind, CleanOutcome};
use crate::platform;
use crate::proc::{ProcError, SystemTools, Tools};
use crate::running::{Processes, SystemProcesses};
use crate::safety;
use crate::size::{self, Measured};
use crate::store::Settings;
use super::project::{norm, try_norm, SkipSet};
use super::{ScanCtx, Source};

/// Does a resolved (`try_norm`) path lie on another machine? `try_norm`
/// turns `\\?\UNC\host\share` into `\\host\share`, so any leading `\\` (or
/// `//`) counts: a mapped network drive resolves to one.
fn on_network(normalized: &Path) -> bool {
    let s = normalized.to_string_lossy();
    s.starts_with(r"\\") || s.starts_with("//")
}

/// What a fresh measurement rules out.
fn refusal(spec: &CacheSpec, m: &Measured) -> Option<&'static str> {
    if m.unreadable > 0 {
        Some("Part of it can't be read")
    } else if m.has_git && !spec.git_inside_ok {
        Some("Contains a git repository")
    } else if m.links > 0 && spec.tool.is_some() {
        // A tool may follow a junction and delete what it points to.
        Some("Contains a link; Sweep won't let a tool clean it")
    } else {
        None
    }
}

/// The global caches of npm, pnpm, Yarn, Cargo, Gradle, pip and NuGet.
pub struct CacheSource {
    env: CacheEnv,
    /// The user's exclusions only: caches sit in tool areas by design.
    user: SkipSet,
    tools: Box<dyn Tools>,
    procs: Box<dyn Processes>,
}

impl CacheSource {
    pub fn new(env: CacheEnv, user: SkipSet, tools: Box<dyn Tools>, procs: Box<dyn Processes>) -> Self {
        CacheSource { env, user, tools, procs }
    }

    pub fn standard(settings: &Settings) -> Self {
        CacheSource::new(
            CacheEnv::from_process(),
            SkipSet::user_only(&settings.path_exclusions, &settings.name_exclusions),
            Box::new(SystemTools),
            Box::new(SystemProcesses),
        )
    }

    /// Every check that needs no measurement. `path` is `spec`'s location.
    fn assess(&self, spec: &CacheSpec, path: &Path, procs: &Result<Vec<ProcInfo>, String>) -> Result<(), String> {
        match platform::is_reparse(path) {
            Ok(false) => {}
            Ok(true) => return Err("Is a link or cloud folder".into()),
            Err(_) => return Err("Can't be read".into()),
        }
        if !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
            return Err("Not a folder".into());
        }
        safety::no_links_on_path(path).map_err(String::from)?;
        let normalized = try_norm(path).map_err(|_| "Path can't be read".to_string())?;
        // A drive letter mapped to a share (a redirected profile) passes
        // `usable_base`; its resolved form is `\\host\share\...`.
        if on_network(&normalized) {
            return Err("On a network drive".into());
        }
        if self.user.skips_path(&normalized) || self.user.skips_any_name(&normalized) {
            return Err("Excluded by you".into());
        }
        if let Some(r) = busy_reason(spec.busy, procs) {
            return Err(r.into());
        }
        if let Some(t) = &spec.tool {
            if !spec.fallback_delete && self.tools.find(t.program).is_none() {
                return Err(format!("{} is not installed; Sweep never deletes it by hand", t.program));
            }
        }
        Ok(())
    }

    /// How the row will be cleaned, shown on it.
    fn note(&self, spec: &CacheSpec) -> Option<String> {
        let t = spec.tool.as_ref()?;
        Some(match self.tools.find(t.program) {
            Some(_) => format!("Cleaned with {} {}", t.program, t.args.join(" ")),
            None if spec.fallback_delete => format!("{} not found: Sweep deletes the folder", t.program),
            None => format!("{} not found", t.program),
        })
    }

    fn build(&self, spec: &CacheSpec, path: &Path, procs: &Result<Vec<ProcInfo>, String>, ctx: &ScanCtx) -> Candidate {
        let a = self.assess(spec, path, procs);
        // Only an eligible row gets a canonical folder. A refused one may be
        // a link (`canonicalize` would name its target) and must never hide a
        // real row through the by-folder de-duplication or `drop_nested`; an
        // empty canonical also makes its clean refuse (`still_same_folder`).
        let canonical = match &a {
            Ok(()) => fs::canonicalize(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            Err(_) => String::new(),
        };
        let mut c = Candidate {
            id: id_of(spec),
            kind: CandidateKind::Cache,
            path: path.to_string_lossy().into_owned(),
            folder: spec.label.to_string(),
            project: GROUP.to_string(),
            size: None,
            badge: GitBadge::NotApplicable,
            last_touched: None,
            eligible: a.is_ok(),
            reason: a.err(),
            note: self.note(spec),
            pre_ticked: false,
            tick_reason: None,
            canonical,
        };
        defaults::apply_tick(&mut c, ctx.now, ctx.age_days);
        c
    }
}

impl Source for CacheSource {
    fn kind(&self) -> CandidateKind {
        CandidateKind::Cache
    }

    fn detect(&self, ctx: &ScanCtx, found: &(dyn Fn(Candidate) + Sync)) {
        if ctx.cancel.load(Ordering::Relaxed) {
            return;
        }
        let procs = self.procs.snapshot();
        for spec in CACHES {
            let Some(path) = location(spec, &self.env) else { continue };
            // Missing: not a candidate. Anything else odd is shown, refused.
            if fs::symlink_metadata(&path).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
                continue;
            }
            found(self.build(spec, &path, &procs, ctx));
        }
    }

    fn after_measure(&self, c: &mut Candidate, m: &Measured, now: i64, age_days: u32) -> Option<&'static str> {
        let refused = match spec_for_id(&c.id) {
            Some(spec) => refusal(spec, m),
            None => Some("Not a known cache"),
        };
        // The size is known now, so the "> 1 GiB" rule can decide.
        if refused.is_none() {
            defaults::apply_tick(c, now, age_days);
        }
        refused
    }

    fn excluded_now(&self, c: &Candidate) -> bool {
        let p = norm(Path::new(&c.path));
        self.user.skips_path(&p) || self.user.skips_any_name(&p)
    }

    fn clean(&self, c: &Candidate, dry_run: bool) -> CleanOutcome {
        self.clean_cache(c, dry_run)
    }
}
```

- [ ] **Step 4: Write the failing clean-side tests** (add to the `tests` module)

```rust
    /// Scan with every tool installed and nothing running; return the row.
    fn scanned(e: &CacheEnv, key: &str) -> Candidate {
        row(&detect(&source(e, tools(ALL_TOOLS).0, quiet())), key).clone()
    }

    #[test]
    fn tool_is_pinned_to_the_shown_folder_and_freed_is_remeasured() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        let cache = root.join("Local/npm-cache");
        write(&cache.join("_cacache/a.bin"), 100_000);
        write(&cache.join("_logs/l.txt"), 10);
        let c = scanned(&e, "npm");
        let (t, calls) = tools_running(&["npm"], |args| {
            fs::remove_dir_all(Path::new(args.last().unwrap()).join("_cacache")).unwrap();
            Ok(exit(0, ""))
        });
        let out = source(&e, t, quiet()).clean(&c, false);
        assert!(matches!(out, CleanOutcome::Freed { bytes } if bytes >= 100_000), "{out:?}");
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].program, PathBuf::from(r"C:\fake\npm.cmd"));
        assert_eq!(calls[0].args, vec!["cache", "clean", "--force", "--cache", c.path.as_str()]);
        assert_eq!(calls[0].cwd, root.join("sys"), "runs from the Windows folder, never under the profile");
        assert!(calls[0].env.contains(&("npm_config_update_notifier".into(), "false".into())));
        assert!(calls[0].env.contains(&("NoDefaultCurrentDirectoryInExePath".into(), "1".into())));
        assert!(calls[0].env.contains(&("COREPACK_ENABLE_NETWORK".into(), "0".into())));
        let no_rc = root.join("sys").join("sweep-no-user-config").to_string_lossy().into_owned();
        assert!(calls[0].env.contains(&("npm_config_userconfig".into(), no_rc)), "no ~\\.npmrc");
        assert_eq!(calls[0].remove_prefixes, vec!["NODE_", "npm_config_", "PNPM_", "YARN_", "COREPACK_"]);
        assert!(cache.join("_logs/l.txt").exists(), "only what npm removed is gone");
    }

    #[test]
    fn nuget_is_pinned_by_environment_and_pip_env_is_cleaned() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("me/.nuget/packages/x/a"), 10);
        write(&root.join("Local/pip/Cache/a"), 10);
        let (t, calls) = tools(ALL_TOOLS);
        let src = source(&e, t, quiet());
        let nuget = scanned(&e, "nuget");
        src.clean(&nuget, false);
        src.clean(&scanned(&e, "pip"), false);
        let calls = calls.lock().unwrap();
        assert_eq!(calls[0].args, vec!["nuget", "locals", "global-packages", "--clear"]);
        assert!(calls[0].env.contains(&("NUGET_PACKAGES".into(), nuget.path.clone())));
        assert_eq!(calls[0].remove_prefixes, vec!["DOTNET_", "COMPLUS_", "CORECLR_", "COREHOST_", "NUGET_", "MSBUILD"]);
        assert!(calls[0].env.contains(&("DOTNET_NOLOGO".into(), "1".into())));
        let pip = calls[1].args.clone();
        assert_eq!(pip[..3], ["--isolated".to_string(), "cache".to_string(), "purge".to_string()]);
        assert_eq!(pip[3..], ["--cache-dir".to_string(), scanned(&e, "pip").path]);
        assert_eq!(calls[1].remove_prefixes, vec!["PIP_", "PYTHON"]);
    }

    #[test]
    fn tool_failure_or_timeout_deletes_nothing() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        let cache = root.join("Local/npm-cache");
        write(&cache.join("a.bin"), 10);
        let c = scanned(&e, "npm");
        let (t, _) = tools_running(&["npm"], |_| Ok(exit(1, "npm ERR! boom\n\n")));
        assert_eq!(
            source(&e, t, quiet()).clean(&c, false),
            CleanOutcome::Failed { reason: "npm failed (exit code 1): npm ERR! boom".into() }
        );
        let (t, _) = tools_running(&["npm"], |_| Err(ProcError::TimedOut));
        assert_eq!(source(&e, t, quiet()).clean(&c, false), CleanOutcome::Failed { reason: "npm timed out".into() });
        assert!(cache.join("a.bin").exists());
    }

    #[test]
    fn missing_tool_falls_back_to_deleting_only_where_allowed() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a.bin"), 10);
        write(&root.join("Local/pnpm/store/v3/a.bin"), 10);
        let (npm, pnpm) = (scanned(&e, "npm"), scanned(&e, "pnpm"));
        let (t, calls) = tools(&[]);
        let src = source(&e, t, quiet());
        assert!(matches!(src.clean(&npm, false), CleanOutcome::Freed { .. }));
        assert!(!root.join("Local/npm-cache").exists());
        assert!(matches!(&src.clean(&pnpm, false), CleanOutcome::Skipped { reason } if reason.contains("never deletes")));
        assert!(root.join("Local/pnpm/store/v3/a.bin").exists());
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn tool_vanishing_before_it_runs_counts_as_not_installed() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/pnpm/store/v3/a.bin"), 10);
        write(&root.join("Local/Yarn/Cache/a.bin"), 10);
        let (pnpm, yarn) = (scanned(&e, "pnpm"), scanned(&e, "yarn"));
        let (t, _) = tools_running(ALL_TOOLS, |_| Err(ProcError::NotFound));
        let src = source(&e, t, quiet());
        assert!(matches!(src.clean(&pnpm, false), CleanOutcome::Skipped { .. }));
        assert!(root.join("Local/pnpm/store/v3/a.bin").exists());
        assert!(matches!(src.clean(&yarn, false), CleanOutcome::Freed { .. }));
        assert!(!root.join("Local/Yarn/Cache").exists());
    }

    #[test]
    fn folder_caches_delete_only_their_own_subfolder() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        let cargo = root.join("me/.cargo");
        write(&cargo.join("registry/cache/c.crate"), 50_000);
        write(&cargo.join("registry/index/i"), 10);
        write(&cargo.join("registry/src/s.rs"), 10);
        write(&cargo.join("bin/cargo.exe"), 10);
        write(&root.join("me/.gradle/caches/x.jar"), 10);
        write(&root.join("me/.gradle/wrapper/w.jar"), 10);
        let (t, calls) = tools(ALL_TOOLS);
        let src = source(&e, t, quiet());
        let out = src.clean(&scanned(&e, "cargo-registry-cache"), false);
        assert!(matches!(out, CleanOutcome::Freed { bytes } if bytes >= 50_000), "{out:?}");
        assert!(matches!(src.clean(&scanned(&e, "gradle"), false), CleanOutcome::Freed { .. }));
        assert!(!cargo.join("registry/cache").exists());
        for keep in ["registry/index/i", "registry/src/s.rs", "bin/cargo.exe"] {
            assert!(cargo.join(keep).exists(), "{keep}");
        }
        assert!(!root.join("me/.gradle/caches").exists());
        assert!(root.join("me/.gradle/wrapper/w.jar").exists());
        let aside = |d: &Path| fs::read_dir(d).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains("sweep-deleting"));
        assert!(!aside(&cargo.join("registry")) && !aside(&root.join("me/.gradle")), "nothing left aside");
        assert!(calls.lock().unwrap().is_empty(), "no tool for folder caches");
    }

    #[test]
    fn cargo_checkouts_with_git_inside_are_cleaned_other_caches_are_not() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("me/.cargo/git/checkouts/dep-1/abc/.git/HEAD"), 10);
        write(&root.join("Local/npm-cache/a"), 10);
        let (co, npm) = (scanned(&e, "cargo-git-checkouts"), scanned(&e, "npm"));
        write(&root.join("Local/npm-cache/sub/.git/HEAD"), 10); // appears after the scan
        let src = source(&e, tools(ALL_TOOLS).0, quiet());
        assert!(matches!(src.clean(&co, false), CleanOutcome::Freed { .. }));
        assert_eq!(src.clean(&npm, false), CleanOutcome::Skipped { reason: "Contains a git repository".into() });
        assert!(root.join("Local/npm-cache/a").exists());
    }

    #[test]
    fn unreadable_subfolder_since_the_scan_is_skipped() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("me/.gradle/caches/a"), 10);
        fs::create_dir_all(root.join("me/.gradle/caches/sub")).unwrap();
        let c = scanned(&e, "gradle");
        let _deny = Deny::new(&root.join("me/.gradle/caches/sub"), "RD");
        let out = source(&e, tools(ALL_TOOLS).0, quiet()).clean(&c, false);
        assert_eq!(out, CleanOutcome::Skipped { reason: "Part of it can't be read".into() });
        assert!(root.join("me/.gradle/caches/a").exists());
    }

    #[test]
    fn dry_run_runs_nothing_and_deletes_nothing() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a.bin"), 50_000);
        write(&root.join("me/.gradle/caches/a"), 10);
        let (t, calls) = tools(ALL_TOOLS);
        let src = source(&e, t, quiet());
        assert!(matches!(src.clean(&scanned(&e, "npm"), true), CleanOutcome::DryRun { bytes } if bytes >= 50_000));
        assert!(matches!(src.clean(&scanned(&e, "gradle"), true), CleanOutcome::DryRun { .. }));
        assert!(calls.lock().unwrap().is_empty());
        assert!(root.join("Local/npm-cache/a.bin").exists());
        assert!(root.join("me/.gradle/caches/a").exists());
    }

    #[test]
    fn location_change_swap_busy_or_exclusion_since_the_scan_is_skipped() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a"), 10);
        write(&root.join("me/.cargo/registry/cache/a"), 10);
        let (npm, cargo) = (scanned(&e, "npm"), scanned(&e, "cargo-registry-cache"));
        let skipped = |r: &str| CleanOutcome::Skipped { reason: r.into() };

        let moved = CacheEnv { local_app_data: Some(root.join("Local2")), ..e.clone() };
        assert_eq!(source(&moved, tools(ALL_TOOLS).0, quiet()).clean(&npm, false), skipped("Cache location changed since the scan"));
        let unset = CacheEnv { local_app_data: None, ..e.clone() };
        assert_eq!(source(&unset, tools(ALL_TOOLS).0, quiet()).clean(&npm, false), skipped("Cache location is no longer set"));

        let busy = Ok(vec![p("rustc.exe", None)]);
        assert_eq!(source(&e, tools(ALL_TOOLS).0, busy).clean(&cargo, false), skipped("Cargo or rustc is running"));

        let user = SkipSet::user_only(&[], &["npm-cache".into()]);
        assert_eq!(source_with(&e, user, tools(ALL_TOOLS).0, quiet()).clean(&npm, false), skipped("Excluded by you"));

        fs::rename(root.join("Local/npm-cache"), root.join("Local/old")).unwrap();
        junction(&root.join("Local").join("npm-cache"), &root.join("Local").join("old"));
        assert_eq!(source(&e, tools(ALL_TOOLS).0, quiet()).clean(&npm, false), skipped("Moved or replaced since the scan"));
        assert!(root.join("Local/old/a").exists());
        assert!(root.join("me/.cargo/registry/cache/a").exists());
    }

    #[test]
    fn a_link_inside_a_tool_cleaned_cache_stops_the_tool() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("precious").join("keep.txt"), 10);
        let http = root.join("Local").join("pip").join("Cache").join("http");
        fs::create_dir_all(&http).unwrap();
        let c = scanned(&e, "pip");
        junction(&http.join("link"), &root.join("precious")); // appears after the scan
        let (t, calls) = tools(ALL_TOOLS);
        let out = source(&e, t, quiet()).clean(&c, false);
        assert_eq!(out, CleanOutcome::Skipped { reason: "Contains a link; Sweep won't let a tool clean it".into() });
        assert!(calls.lock().unwrap().is_empty());
        assert!(root.join("precious").join("keep.txt").exists());
    }

    #[test]
    fn a_tool_that_fails_part_way_reports_partial() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        let cache = root.join("Local").join("npm-cache");
        write(&cache.join("_cacache").join("a.bin"), 100_000);
        write(&cache.join("_logs").join("l.txt"), 10);
        let c = scanned(&e, "npm");
        let (t, _) = tools_running(&["npm"], |args| {
            fs::remove_dir_all(Path::new(args.last().unwrap()).join("_cacache")).unwrap();
            Ok(exit(1, "EPERM"))
        });
        let out = source(&e, t, quiet()).clean(&c, false);
        assert!(
            matches!(&out, CleanOutcome::Partial { freed, reason } if *freed >= 100_000 && reason.contains("EPERM")),
            "{out:?}"
        );
    }

    #[test]
    fn no_system_folder_means_no_tool_run() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local").join("npm-cache").join("a"), 10);
        let c = scanned(&e, "npm");
        for sys in [
            None,
            Some(PathBuf::from(r"\\srv\share\Windows")),
            Some(PathBuf::from("Windows")),
            Some(root.join("missing")),
        ] {
            let (t, calls) = tools(ALL_TOOLS);
            let bad_sys = CacheEnv { system_root: sys.clone(), ..e.clone() };
            assert_eq!(
                source(&bad_sys, t, quiet()).clean(&c, false),
                CleanOutcome::Skipped { reason: "Can't find a safe folder to run npm in".into() },
                "{sys:?}"
            );
            assert!(calls.lock().unwrap().is_empty());
        }
        assert!(root.join("Local").join("npm-cache").join("a").exists());
    }

    #[test]
    fn a_tool_whose_environment_cant_be_cleared_deletes_nothing() {
        // `SystemTools::run` refuses (ProcError::Io) when a variable of the
        // tool's families can't be removed by name: Failed, never a fallback.
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a.bin"), 10);
        let c = scanned(&e, "npm");
        let (t, _) = tools_running(&["npm"], |_| {
            Err(ProcError::Io(std::io::Error::other("can't clear environment variable NODE_?")))
        });
        let out = source(&e, t, quiet()).clean(&c, false);
        assert!(matches!(&out, CleanOutcome::Failed { reason } if reason.contains("can't clear")), "{out:?}");
        assert!(root.join("Local/npm-cache/a.bin").exists());
    }

    #[test]
    fn a_folder_swapped_while_the_tool_runs_is_reported() {
        // Decision 22's accepted window: not prevented, but never reported
        // as a success.
        let (_t, root) = tmp();
        let e = temp_env(&root);
        let cache = root.join("Local").join("npm-cache");
        write(&cache.join("a.bin"), 10);
        write(&root.join("precious").join("keep.txt"), 10);
        let c = scanned(&e, "npm");
        let (at, old, precious) = (cache.clone(), root.join("Local").join("old"), root.join("precious"));
        let (t, _) = tools_running(&["npm"], move |_| {
            fs::rename(&at, &old).unwrap();
            junction(&at, &precious);
            Ok(exit(0, ""))
        });
        let out = source(&e, t, quiet()).clean(&c, false);
        assert!(matches!(&out, CleanOutcome::Failed { reason } if reason.contains("while npm ran")), "{out:?}");
        assert!(root.join("precious").join("keep.txt").exists());
    }

    #[test]
    fn yarn_ignores_profile_rc_files() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/Yarn/Cache/a"), 10);
        let (t, calls) = tools(ALL_TOOLS);
        source(&e, t, quiet()).clean(&scanned(&e, "yarn"), false);
        assert_eq!(calls.lock().unwrap()[0].args[0], "--no-default-rc");
    }

    #[test]
    fn unknown_cache_id_is_skipped() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a"), 10);
        let mut c = scanned(&e, "npm");
        c.id = "cache:nope".into();
        assert_eq!(
            source(&e, tools(ALL_TOOLS).0, quiet()).clean(&c, false),
            CleanOutcome::Skipped { reason: "Not a known cache".into() }
        );
        assert!(root.join("Local/npm-cache/a").exists());
    }
```

- [ ] **Step 5: Run to see them fail**

Run: `cargo test caches::tests`
Expected: compile error, `clean_cache` not found.

- [ ] **Step 6: Implement the clean side** (add to `caches.rs`, after `impl Source for CacheSource`)

```rust
impl CacheSource {
    fn clean_cache(&self, c: &Candidate, dry_run: bool) -> CleanOutcome {
        let skipped = |r: &str| CleanOutcome::Skipped { reason: r.to_string() };
        let Some(spec) = spec_for_id(&c.id) else {
            return skipped("Not a known cache");
        };
        // Still exactly where this cache lives, judged from the environment now.
        let Some(expected) = location(spec, &self.env) else {
            return skipped("Cache location is no longer set");
        };
        if c.path.to_lowercase() != expected.to_string_lossy().to_lowercase() {
            return skipped("Cache location changed since the scan");
        }
        let path = expected.as_path();
        if let Err(r) = safety::still_same_folder(path, &c.canonical) {
            return skipped(r);
        }
        if let Err(reason) = self.assess(spec, path, &self.procs.snapshot()) {
            return CleanOutcome::Skipped { reason };
        }
        let Some(m) = size::measure_alone(path) else {
            return skipped("Can't be read right now");
        };
        if let Some(r) = refusal(spec, &m) {
            return skipped(r);
        }
        // The checks above take a while: re-check for a swapped-in link right
        // before acting.
        if let Err(r) = safety::still_same_folder(path, &c.canonical) {
            return skipped(r);
        }
        if dry_run {
            return CleanOutcome::DryRun { bytes: m.bytes };
        }
        match &spec.tool {
            None => delete::delete_moved_aside(path, m.bytes),
            Some(t) => self.run_tool(spec, t, path, &c.canonical, m.bytes),
        }
    }

    /// Run the cache's own tool, pinned to `path`. Only a tool that isn't
    /// installed leads to deleting by hand, and only where the table allows.
    fn run_tool(&self, spec: &CacheSpec, t: &Tool, path: &Path, canonical: &str, before: u64) -> CleanOutcome {
        let not_installed = || {
            if spec.fallback_delete {
                delete::delete_moved_aside(path, before)
            } else {
                CleanOutcome::Skipped {
                    reason: format!("{} is not installed; Sweep never deletes it by hand", t.program),
                }
            }
        };
        let Some(program) = self.tools.find(t.program) else {
            return not_installed();
        };
        // Never a folder under the profile or a scan root: npm, pnpm, Yarn and
        // dotnet look for project files and config (`package.json`, `.npmrc`,
        // `.yarnrc`, `global.json`, `NuGet.Config`) in the working folder and
        // every folder above it. The Windows folder (from the OS) and its
        // drive root are admin-owned; it must resolve to a local folder.
        let Some(cwd) = self
            .env
            .system_root
            .as_deref()
            .filter(|p| usable_base(p) && try_norm(p).is_ok_and(|n| !on_network(&n)))
        else {
            return CleanOutcome::Skipped { reason: format!("Can't find a safe folder to run {} in", t.program) };
        };
        let Some(path_str) = path.to_str() else {
            return CleanOutcome::Skipped { reason: "Path can't be passed to the tool".into() };
        };
        // Per-user rc files at the profile root (`~\.npmrc`) sit in the home
        // folder's working tree (a git repo on the owner's machine): npm and
        // pnpm are pointed at a user config that doesn't exist, in the
        // admin-owned working folder, so no such file can appear there.
        let no_rc = cwd.join("sweep-no-user-config");
        let Some(no_rc_str) = no_rc.to_str() else {
            return CleanOutcome::Skipped { reason: format!("Can't find a safe folder to run {} in", t.program) };
        };
        if t.no_user_config.is_some() && fs::symlink_metadata(&no_rc).is_ok() {
            return CleanOutcome::Skipped { reason: format!("{} exists; Sweep won't run {}", no_rc.display(), t.program) };
        }
        let mut args: Vec<String> = t.args.iter().map(|a| a.to_string()).collect();
        // A `.cmd` shim finds `node` by name: never in the working folder.
        let mut env: Vec<(&str, &str)> = vec![("NoDefaultCurrentDirectoryInExePath", "1")];
        env.extend_from_slice(t.extra_env);
        if let Some(var) = t.no_user_config {
            env.push((var, no_rc_str));
        }
        match t.pin {
            Pin::Arg(flag) => {
                args.push(flag.to_string());
                args.push(path_str.to_string());
            }
            Pin::Env(var) => env.push((var, path_str)),
        }
        // The tool's variable families are cleared first, then `env` is set
        // (so the `NUGET_PACKAGES` pin survives clearing `NUGET_*`). If a
        // family member can't be cleared, the tool doesn't run: Failed.
        let outcome = match self.tools.run(&program, &args, cwd, &env, t.remove_prefixes) {
            Ok(o) if o.code == Some(0) => CleanOutcome::Freed { bytes: before.saturating_sub(remaining(path)) },
            Ok(o) => after_failure(
                path,
                before,
                format!("{} failed ({}): {}", t.program, exit_text(o.code), last_line(&o.stderr)),
            ),
            // Only a program that is really gone counts as not installed; a
            // spawn that says "not found" for any other reason is a failure.
            Err(ProcError::NotFound)
                if fs::symlink_metadata(&program).is_err_and(|e| e.kind() == ErrorKind::NotFound) =>
            {
                return not_installed();
            }
            Err(e) => after_failure(path, before, format!("{} {e}", t.program)),
        };
        // The tool resolved the path by name for its whole run (Decision 22's
        // accepted window): say so if the folder was swapped meanwhile. A
        // folder the tool removed itself is fine.
        match safety::still_same_folder(path, canonical) {
            Err(r) if r != "No longer exists" => CleanOutcome::Failed {
                reason: format!("{r} while {} ran; check {}", t.program, path.display()),
            },
            _ => outcome,
        }
    }
}

/// A tool failed or timed out: Partial if some of the cache went, else Failed.
fn after_failure(path: &Path, before: u64, reason: String) -> CleanOutcome {
    let left = remaining(path);
    if left < before {
        CleanOutcome::Partial { freed: before - left, reason }
    } else {
        CleanOutcome::Failed { reason }
    }
}

/// Bytes left at `path` after a tool ran: 0 if the folder is gone; if it
/// can't be measured, `u64::MAX`, so nothing is claimed as freed.
fn remaining(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => 0,
        _ => size::measure_alone(path).map_or(u64::MAX, |m| m.bytes),
    }
}

fn exit_text(code: Option<i32>) -> String {
    code.map_or_else(|| "no exit code".to_string(), |c| format!("exit code {c}"))
}

/// The last non-empty line of a tool's error output, at most 200 characters.
fn last_line(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no message");
    line.chars().take(200).collect()
}
```

- [ ] **Step 7: Run the tests**

Run: `cargo test` then `cargo clippy --all-targets -- -D warnings`
Expected: all pass, no warnings (`caches` still carries its Task 8 marker). The `ProcError::TimedOut` display is `timed out`, so the timeout reason is exactly `npm timed out`.

- [ ] **Step 8: Commit**

```bash
git add src-tauri/src/sources/caches.rs
git commit -m "feat(caches): detect, re-check and clean global caches"
```

---

### Task 8: Register caches; history records paths; end-to-end tests

**Files:** Modify `src-tauri/src/sources/mod.rs`, `src-tauri/src/clean_cmds.rs`, `src-tauri/src/sweep.rs` (test only), and every file carrying a Task 8 dead-code marker (`proc.rs`, `running.rs`, `delete.rs`, `safety.rs`, `size.rs`, `sources/project.rs`, `sources/mod.rs`, as marked).

Nothing else in `clean_cmds.rs` changes: the stop flag, `close_after_clean`, `clean-done`, `scan_status` and `CleanResponse { results, notes }` already treat every item alike, and `blocks_close` holds for the whole clean, cache phase included (Decision 25).

- [ ] **Step 1: Write the failing tests**

Append to the `tests` module of `src-tauri/src/sweep.rs`:

```rust
    #[test]
    fn caches_are_checked_regardless_of_roots_and_sized_after_projects() {
        use crate::proc::{Output, ProcError, Tools};
        use crate::running::{ProcInfo, Processes};
        use crate::sources::caches::{CacheEnv, CacheSource};

        struct PnpmOnly;
        impl Tools for PnpmOnly {
            fn find(&self, name: &str) -> Option<PathBuf> {
                (name == "pnpm").then(|| PathBuf::from(r"C:\fake\pnpm.cmd"))
            }
            fn run(&self, _: &Path, _: &[String], _: &Path, _: &[(&str, &str)], _: &[&str]) -> Result<Output, ProcError> {
                Err(ProcError::NotFound)
            }
        }
        struct NoneRunning;
        impl Processes for NoneRunning {
            fn snapshot(&self) -> Result<Vec<ProcInfo>, String> {
                Ok(vec![])
            }
        }

        let (_t, root) = tmp();
        let store_file = root.join("Local/pnpm/store/v3/files/00/a");
        write(&store_file, 100_000);
        write(&root.join("work/p/package.json"), 2);
        fs::create_dir_all(root.join("work/p/node_modules/.pnpm")).unwrap();
        fs::hard_link(&store_file, root.join("work/p/node_modules/.pnpm/a")).unwrap();

        let mut inp = input(&root.join("work"));
        inp.sources.push(Box::new(CacheSource::new(
            CacheEnv { local_app_data: Some(root.join("Local")), ..CacheEnv::default() },
            SkipSet::user_only(&[], &[]),
            Box::new(PnpmOnly),
            Box::new(NoneRunning),
        )));
        let r = run_scan(&inp, &AtomicBool::new(false), &VecSink::default());
        let nm = r.candidates.iter().find(|c| c.kind == CandidateKind::ProjectFolder).unwrap();
        let store = r.candidates.iter().find(|c| c.id == "cache:pnpm").expect("cache found outside the roots");
        assert!(nm.size.unwrap() >= 100_000, "the shared file counts toward the project");
        assert!(store.size.unwrap() < 100_000, "and not again toward the store");
        assert!(store.eligible, "{:?}", store.reason);
        assert!(!store.pre_ticked);
    }
```

Append to the `tests` module of `src-tauri/src/clean_cmds.rs`:

```rust
    fn npm_cache_row(path: &str) -> Candidate {
        Candidate {
            id: "cache:npm".into(),
            kind: crate::model::CandidateKind::Cache,
            path: path.into(),
            folder: "npm cache".into(),
            project: "Global caches".into(),
            size: Some(10),
            badge: crate::git::GitBadge::NotApplicable,
            last_touched: None,
            eligible: true,
            reason: None,
            note: None,
            pre_ticked: false,
            tick_reason: None,
            canonical: path.into(),
        }
    }

    #[test]
    fn results_keep_cache_rows_unless_the_user_excluded_them() {
        // The real npm-cache location sits in AppData, protected for project
        // folders: that protection must not mark cache rows "Excluded by you".
        let local = std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA set");
        let path = format!(r"{local}\npm-cache");
        let r = ScanResult {
            scan_id: "s1".into(),
            started_at: 0,
            finished_at: Some(1),
            candidates: vec![npm_cache_row(&path)],
            skipped_dirs: 0,
            cancelled: false,
        };
        let (_s, st) = state_with(r);
        st.store.save_settings(&Settings::default()).unwrap();
        assert!(st.results().unwrap().unwrap().candidates[0].eligible);
        let excluded = Settings { path_exclusions: vec![path.clone()], ..Settings::default() };
        st.store.save_settings(&excluded).unwrap();
        let c = &st.results().unwrap().unwrap().candidates[0];
        assert!(!c.eligible);
        assert_eq!(c.reason.as_deref(), Some("Excluded by you"));
    }

    #[test]
    fn history_records_the_folder_path_not_the_id() {
        let c = npm_cache_row(r"C:\L\npm-cache");
        assert_eq!(history_path(&[c], "cache:npm"), r"C:\L\npm-cache");
        assert_eq!(history_path(&[], "x"), "x");
    }
```

- [ ] **Step 2: Run to see them fail**

Run: `cargo test`
Expected: `history_path` not found (compile error). Once that exists, `results_keep_cache_rows_unless_the_user_excluded_them` fails because `standard()` has no cache source yet (the row is refused).

- [ ] **Step 3: Register the cache source**

In `src-tauri/src/sources/mod.rs`, replace `standard`:

```rust
/// The sources for a real scan or clean, from the user's settings. Caches
/// are checked whatever the roots are.
pub fn standard(settings: &Settings, git: Arc<GitCache>) -> Sources {
    vec![
        Box::new(project::ProjectSource::new(
            settings.roots.iter().map(PathBuf::from).collect(),
            SkipSet::standard(&settings.path_exclusions, &settings.name_exclusions),
            git,
        )),
        Box::new(caches::CacheSource::standard(settings)),
    ]
}
```

- [ ] **Step 4: History lines record paths**

In `src-tauri/src/clean_cmds.rs`, add above `#[tauri::command] pub async fn clean`:

```rust
/// What a history line records for an item: its folder's path (a cache's id
/// is `cache:<name>`, not a path).
fn history_path(cands: &[Candidate], id: &str) -> String {
    cands
        .iter()
        .find(|c| c.id == id)
        .map_or_else(|| id.to_string(), |c| c.path.clone())
}
```

The only `HistoryEntry` is built in step 1's `HistoryLog::record(&self, r, dry_run)` (`path: r.id.clone()`). Give it the path:

```rust
    fn record(&self, path: &str, r: &CleanItemResult, dry_run: bool) -> Option<String> {
        let written = {
            let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            self.store.append_history(&[HistoryEntry {
                at: now_secs(),
                path: path.to_string(),
                outcome: r.outcome.clone(),
                dry_run,
            }])
        };
        // the `match written { … }` that returns the once-per-clean note stays
```

In `clean`'s per-item callback (which can borrow `cands`), change `history.record(r, dry)` to `history.record(&history_path(&cands, &r.id), r, dry)`. In the test `a_failed_history_write_is_reported_once`, change the three `record(&r, false)` calls to `record("p", &r, false)`. A failed history write is still returned once, as a note, whatever the kind.

- [ ] **Step 5: Remove the dead-code markers**

Everything added since Task 2 is now reachable from `standard()`. Delete every `#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8` line (including the one on `pub mod caches;`):

```bash
grep -rn "used from Task 8" src
```

Expected after the edits: no output.

- [ ] **Step 6: Run everything**

Run: `cargo test` then `cargo clippy --all-targets -- -D warnings`
Expected: all pass, no warnings. If clippy reports an item still unused, it is genuinely dead: delete it rather than re-adding an `allow`.

- [ ] **Step 7: Commit**

```bash
git add src-tauri/src
git commit -m "feat(caches): scan and clean global caches; history records paths"
```

---

### Task 9: Frontend: show caches

Checked against the finished step-1 frontend (`f6552c5`): `CleanView` has the stop button, the close offer, the mid-clean reattach (`scanStatus`, `clean-done`) and the notes line; `useScan` has the mid-scan reattach. None of that needs a change for caches (Decision 25): the edits below change only the lines named. `useScan.ts` is not edited.

**Files:** Modify `src/api.ts`, `src/clean/testData.ts`, `src/clean/grouping.ts`, `src/clean/CandidateList.tsx`, `src/clean/SummaryBar.tsx`, `src/clean/ConfirmDialog.tsx`, `src/clean/CleanView.tsx`; tests `src/clean/grouping.test.ts`, `src/clean/CandidateList.test.tsx`, `src/clean/ConfirmDialog.test.tsx`, `src/clean/useScan.test.tsx`.

- [ ] **Step 1: Types and test data**

In `src/api.ts`:

```ts
export type GitBadge = "clean" | "dirty" | "noGit" | "unknown" | "notApplicable";
export type CandidateKind = "projectFolder" | "cache";
```

and in `interface Candidate`, change `kind: "projectFolder";` to `kind: CandidateKind;`.

Append to `src/clean/testData.ts`:

```ts
export function cacheCand(over: Partial<Candidate> & { id: string }): Candidate {
  return cand({
    kind: "cache",
    folder: "npm cache",
    project: "Global caches",
    badge: "notApplicable",
    lastTouched: null,
    ...over,
  });
}
```

- [ ] **Step 2: Write the failing tests**

Append to `src/clean/grouping.test.ts` (add `noun` to the import from `./grouping` and `cacheCand` to the import from `./testData`):

```ts
test("caches group together under Global caches in both views", () => {
  const list = [
    cacheCand({ id: "cache:npm", folder: "npm cache", size: 3 }),
    cacheCand({ id: "cache:pip", folder: "pip cache", size: 4 }),
    cand({ id: "x", folder: "node_modules", size: 1 }),
  ];
  for (const by of ["project", "kind"] as const) {
    const g = groupCandidates(list, by).find((x) => x.label === "Global caches")!;
    expect(g.candidates.map((c) => c.id)).toEqual(["cache:pip", "cache:npm"]);
    expect(g.total).toBe(7);
  }
});

test("noun says folders until caches are in", () => {
  expect(noun([cand({ id: "a" })])).toBe("folder");
  expect(noun([cand({ id: "a" }), cand({ id: "b" })])).toBe("folders");
  expect(noun([cand({ id: "a" }), cacheCand({ id: "cache:npm" })])).toBe("items");
  expect(noun([cacheCand({ id: "cache:npm" })], 1)).toBe("item");
});
```

Append to `src/clean/CandidateList.test.tsx` (add `cacheCand` to the `./testData` import):

```tsx
test("a cache row is named by its label in both groupings and shows no git badge", () => {
  const c = cacheCand({ id: "cache:npm", folder: "npm cache", path: "C:\\L\\npm-cache" });
  for (const by of ["project", "kind"] as const) {
    const { unmount } = render(
      <CandidateList
        rows={flatten(groupCandidates([c], by))}
        groupBy={by}
        selection={new Set()}
        now={0}
        onToggle={() => {}}
        onToggleGroup={() => {}}
        onContextMenu={() => {}}
      />,
    );
    expect(screen.getByRole("checkbox", { name: "npm cache" })).toBeTruthy();
    expect(screen.getByText("Global caches")).toBeTruthy();
    expect(screen.queryByText(/git/)).toBeNull();
    unmount();
  }
});
```

Append to `src/clean/ConfirmDialog.test.tsx` (add `cacheCand` to the `./testData` import; the dialog's sentence today is "`{n} folders will be permanently deleted. They can be rebuilt, but not restored.`"):

```tsx
test("caches change the wording and say how they are cleaned", () => {
  const mixed = [...items, cacheCand({ id: "cache:npm", size: 1_000_000 })];
  render(<ConfirmDialog items={mixed} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByText(/4 items will be permanently deleted/)).toBeTruthy();
  expect(screen.getByText(/cleaned with their own tool/)).toBeTruthy();
  expect(screen.getByText(`Global caches: 1 · ${humanSize(1_000_000)}`)).toBeTruthy();
});

test("no cache sentence when only project folders are selected", () => {
  render(<ConfirmDialog items={items} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.queryByText(/cleaned with their own tool/)).toBeNull();
});
```

Append to `src/clean/useScan.test.tsx` (add `cacheCand` to the `./testData` import). This guards behaviour step 1 already has (untouched rows follow the final pre-tick), which caches depend on because they are only measured at the end:

```tsx
test("a row first pre-ticked in the final results (a cache measured last) is ticked", async () => {
  const { hook, id } = await startScan();
  const npm = cacheCand({ id: "cache:npm", preTicked: false, tickReason: "Not measured yet" });
  act(() => h.found!({ scanId: id, candidate: npm }));
  await waitFor(() => expect(hook.result.current.result!.candidates).toHaveLength(1));
  expect(hook.result.current.selection.has("cache:npm")).toBe(false);
  h.api.getResults.mockResolvedValue(
    fresh({ scanId: id, candidates: [{ ...npm, size: 2 ** 31, preTicked: true, tickReason: null }] }),
  );
  act(() => h.done!({ scanId: id, skippedDirs: 0, cancelled: false }));
  await waitFor(() => expect(hook.result.current.selection.has("cache:npm")).toBe(true));
});
```

- [ ] **Step 3: Run to see them fail**

Run: `npm test`
Expected: the grouping, CandidateList and ConfirmDialog tests fail (`noun` missing, caches grouped by folder name, title is "Global caches" in the kind view, no cache sentence). The useScan test should already pass (`finish` selects `choice.get(c.id) ?? c.preTicked`); if it fails, stop and find out why before touching `useScan`.

- [ ] **Step 4: Implement**

`src/clean/grouping.ts`: replace the key/label lines in `groupCandidates` and add `noun`:

```ts
export const CACHE_GROUP = "Global caches";

/** Group key and label. Caches form one group in both views (":" can't occur in a folder name). */
function groupOf(c: Candidate, by: GroupBy): { key: string; label: string } {
  if (by === "project") return { key: c.project, label: c.project };
  if (c.kind === "cache") return { key: ":caches", label: CACHE_GROUP };
  const k = c.folder.toLowerCase();
  return { key: k, label: k };
}

export function groupCandidates(cands: Candidate[], by: GroupBy): Group[] {
  const map = new Map<string, Group>();
  for (const c of cands) {
    const { key, label } = groupOf(c, by);
    let g = map.get(key);
    if (!g) {
      g = { key, label, candidates: [], total: 0 };
      map.set(key, g);
    }
    g.candidates.push(c);
    g.total += c.size ?? 0;
  }
  const groups = [...map.values()];
  for (const g of groups) g.candidates.sort(bySizeDesc);
  return groups.sort((a, b) => b.total - a.total);
}

/** "folder(s)" while every item is a project folder; "item(s)" once caches are in. */
export function noun(items: Candidate[], n: number = items.length): string {
  const word = items.some((c) => c.kind !== "projectFolder") ? "item" : "folder";
  return n === 1 ? word : `${word}s`;
}
```

`src/clean/CandidateList.tsx`: add `notApplicable: ""` to `BADGE`, and in `ItemRow` replace the `title` and `sub` lines with:

```tsx
  // A cache is named by its label; a project folder by whichever of folder
  // and project the grouping doesn't already show.
  const named = c.kind === "cache" || props.groupBy === "project";
  const title = named ? c.folder : c.project;
  const subId = useId();
  // Eligible rows show why they are (not) ticked and any note; ineligible rows lead with the reason.
  const parts = c.eligible ? [c.tickReason, c.note] : [c.reason, c.note];
  const sub = parts.filter(Boolean).join(" · ") || (named ? c.path : c.folder);
```

`src/clean/SummaryBar.tsx`: add an optional `noun?: string` prop and render `reclaimable in {props.count} {props.noun ?? "folders"}`.

`src/clean/ConfirmDialog.tsx`: import `noun` from `./grouping`; replace the `n === 1 ? "folder" : "folders"` expression with `noun(items)`; and right after that paragraph add:

```tsx
        {!dryRun && items.some((c) => c.kind === "cache") && (
          <p>
            Caches are cleaned with their own tool (npm, pnpm, yarn, pip, dotnet) where it is installed; Cargo and
            Gradle caches are deleted.
          </p>
        )}
```

`src/clean/CleanView.tsx`: add `noun` to the `./grouping` import and pass `noun={noun(cands, t.count)}` to `<SummaryBar>`. The finished-clean line comes from `cleanSummary(results, confirmedDryRun)`, which uses the module-level `folders(n)` helper, and `CleanItemResult` has no kind, so give it the confirmed items:

```tsx
/**
 * One line for a finished clean. The mode comes from the outcomes (the
 * backend can force a dry run); `dryRun`, the mode the user confirmed, only
 * when they can't tell (all skipped, or none). `items` (the confirmed ones)
 * decide "folders" or "items".
 */
export function cleanSummary(results: CleanItemResult[], confirmedDryRun: boolean, items: Candidate[] = []): string {
  const folders = (n: number) => `${n} ${noun(items, n)}`;
  // …rest of the body unchanged…
}
```

Delete the module-level `const folders`. The `summary` state is `{ results, dryRun, notes }` today: make it `{ results: CleanItemResult[]; dryRun: boolean; notes: string[]; items: Candidate[] }`, set `items: c.items` in `reclaim`'s `setSummary({ results, dryRun: c.dryRun, notes, items: c.items })`, and render `cleanSummary(summary.results, summary.dryRun, summary.items)`. The notes line and the reattach path (`ended()` → reload, no summary) are unchanged. In the `problems` list, a cache's id (`cache:npm`) means nothing to the user: change `title={r.id}` to `title={summary.items.find((c) => c.id === r.id)?.path ?? r.id}`. Existing `cleanSummary` tests keep passing (no items means "folders"). Add to `src/clean/CleanView.test.tsx`:

```tsx
test("the clean summary counts items once caches are in", () => {
  const results = [
    { id: "a", outcome: { status: "freed" as const, bytes: 10 } },
    { id: "cache:npm", outcome: { status: "freed" as const, bytes: 10 } },
  ];
  const items = [cand({ id: "a" }), cacheCand({ id: "cache:npm" })];
  expect(cleanSummary(results, false, items)).toMatch(/from 2 items/);
  expect(cleanSummary(results, false)).toMatch(/from 2 folders/);
});
```

(`cleanSummary` is already imported from `./CleanView`; change the `./testData` import to `import { cacheCand, cand } from "./testData";`).

- [ ] **Step 5: Type-check, test, build**

Run: `npm test` then `npm run build`
Expected: all tests pass; build succeeds with no type errors (`BADGE` is a `Record<GitBadge, string>`, so the build fails until it has `notApplicable`).

- [ ] **Step 6: Commit**

```bash
git add src
git commit -m "feat(ui): show global caches in the Clean tab"
```

---

### Task 10: README

**Files:** Modify `README.md`.

- [ ] **Step 1: Extend the intro and Safety section**

After the intro paragraph, add:

```markdown
It also finds the global caches of npm, pnpm, Yarn, Cargo, Gradle, pip and NuGet
and cleans them with the tool's own command where there is one.
```

At the end of the **Safety** section (after step 1's paragraph about git never running a repository's commands, before "Deletes are permanent"), add:

```markdown
Caches are only ever looked for at their fixed locations under `%LOCALAPPDATA%`
and `%USERPROFILE%` (never on a network path). Each tool is told exactly which
folder to clean, runs from the Windows folder so no project's config can reach
it, and runs without inherited variables that could change what it does. If the
tool fails, nothing is deleted by hand. The pnpm store is never deleted, only
pruned. Cargo and Gradle caches are skipped while Cargo or a Gradle daemon is
running. A cache tool already running when you press Stop finishes first (at
most 15 minutes).
```

- [ ] **Step 2: Commit**

```bash
git add README.md
git commit -m "docs: README covers global caches"
```

---

### Task 11: Manual verification on the owner's machine

- [ ] **Step 1: See which caches exist**

```powershell
$L = $env:LOCALAPPDATA; $U = $env:USERPROFILE
"$L\npm-cache","$L\pnpm\store","$L\Yarn\Cache","$U\.cargo\registry\cache","$U\.cargo\registry\src","$U\.cargo\git\checkouts","$U\.gradle\caches","$L\pip\Cache","$U\.nuget\packages" |
  ForEach-Object { "{0,-60} {1}" -f $_, (Test-Path -LiteralPath $_) }
```

- [ ] **Step 2: Run in dev**

Run: `npm run tauri dev`, Rescan.
Expected:
- A **Global caches** group with one row per folder that exists in Step 1, and none for the others.
- Each row's note says how it will be cleaned ("Cleaned with npm cache clean --force", or "… not found: Sweep deletes the folder").
- If Yarn is installed, check by hand that Yarn 1 accepts the flag Sweep passes: `cd $env:windir; yarn --no-default-rc cache dir` prints a folder, no error. If it errors, the Yarn row will report Failed (nothing deleted); report it rather than dropping the flag.
- Cargo rows say "Cargo or rustc is running": in dev, `cargo` is Sweep's parent process (Decision 7). This is expected.
- Project rows look as they did after step 1 (e.g. Recast's `target`), and no project row is under `AppData` or a dot-folder.

- [ ] **Step 3: Cargo rows in a release build**

Close VS Code (rust-analyzer runs `cargo`), then run `npm run tauri build` and start `src-tauri\target\release\sweep.exe`.
Expected: Cargo rows are eligible; caches over 1 GB are ticked; the pnpm store is not ticked and says why.

- [ ] **Step 4: Dry run of every cache**

Settings → Dry run on, Save. Tick every cache row, Reclaim.
Expected: the dialog lists "Global caches: N · …" and says nothing will be deleted. The summary says "Dry run: would free …". `%APPDATA%\Sweep\history.jsonl` has one line per cache with `"dryRun":true` and a `path` like `C:\\Users\\…\\npm-cache` (not `cache:npm`). Step 1's folders are unchanged.

- [ ] **Step 5: Spot-check one size**

```powershell
(Get-ChildItem -LiteralPath "$env:LOCALAPPDATA\npm-cache" -Recurse -Force -File | Measure-Object Length -Sum).Sum / 1GB
```

Expected: within ~10% of Sweep's figure.

- [ ] **Step 6: One real tool clean**

In the release build from Step 3 (not `tauri dev`, whose `PATH` starts with the repo's `node_modules.bin`, which Sweep skips anyway), Dry run off. Untick everything except **npm cache**, Reclaim.
Expected: Freed shown. `%LOCALAPPDATA%\npm-cache\_cacache` is gone or nearly empty, and `npm-cache\_logs` is still there (npm cleaned, not Sweep). `npm install` in any project still works.

- [ ] **Step 7: Never sweep this**

Right-click the **Yarn cache** (or any cache) row → Never sweep this.
Expected: the row becomes "Excluded by you", stays so after closing and reopening, and its path is in Settings → path exclusions. Remove it from Settings afterwards.

- [ ] **Step 8: Closing the window during a cache clean**

Turn Dry run off, tick a large cache that is cleaned by deleting (Gradle or Cargo registry sources, if it's safe to re-download them), Reclaim, and try to close the window while it runs.
Expected: step 1's close guard holds: the window stays open and shows "Cleaning — wait for it to finish before closing Sweep." with **Stop after current items and close**. The clean finishes and its history lines are written. Repeat with a tool-cleaned cache (e.g. pip) and press **Stop after current items and close**: the tool finishes, any later cache shows "Stopped by you" in history, then Sweep closes.

- [ ] **Step 9: Stop and reload mid-clean**

Tick a project folder and two caches, Reclaim, and press **Stop after current items** while the first cache is being cleaned. Expected: that cache finishes; the second is "Stopped by you". Run it again and reload the page (Ctrl+R / F5) while a cache is being cleaned. Expected: the page shows `Cleaning n/m…` with the Stop button, and at the end reloads the results (step 1's reattach). Reload once mid-scan too: cache rows appear by the end of the scan.

- [ ] **Step 10: Opus review of the finished work** (owner rule)

Dispatch an Opus subagent (`model: opus`), read-only, to review the step-2 diff (`git diff f6552c5..HEAD`) adversarially against this plan and the spec: does every cache path stay pinned, can any tool run with repo-controlled config or inherited code-injection variables, can any error path delete, do stop/close/reattach/history notes cover caches, does CI's clippy pass. Fold its findings in (new commits), then re-run `npm test`, `npm run build`, `cargo test` and `cargo clippy --all-targets -- -D warnings`.

- [ ] **Step 11: Report** what was observed, with any differences from the expectations above, and the review's findings and how they were handled.

---

## Self-review (done while writing)

- **Spec coverage:** every cache in the spec table → Task 6 table and Task 7 tests. Env-derived paths, missing = not a candidate → Tasks 6 and 7. Tool fallback only when not found; failure/timeout deletes nothing → Task 7. `.cmd` shims → Task 4. Gradle/Cargo busy skip → Tasks 6 and 7. Pre-tick > 1 GB → Task 6. Re-check before delete for every source → Tasks 3 and 7. Checked regardless of roots → Task 8. Tool commands sequential, 15-min timeout, no console → Tasks 3, 4 and 7. Spec tests "path detection with overridden env vars" and "tool-failed ≠ fallback" → Tasks 6 and 7. Frontend default-tick, grouping and confirm numbers → Task 9.
- **Fail closed:** unknown kind → refused at scan, skipped at clean. Unreadable process list → busy. Unmeasurable after a tool run → 0 freed claimed. Odd entry at a cache location → shown refused. Network or odd base path → no cache looked for; network or odd Windows folder → no tool run. A tool variable that can't be cleared → tool not run, Failed. Every error path returns Skipped or Failed, never a delete.
- **Step-1 conventions carried over (refresh against `f6552c5`):** stop flag before every item, both phases (Task 3); one `GitCache` per clean (Task 3); settings re-read per item (Task 3); `blocks_close`/`close-blocked`, `clean_cancel(close)`, `clean-done`, `scan_status` and UI reattach unchanged and kind-agnostic (Decision 25, Task 11); `CleanResponse.notes` and once-per-clean history note (Task 8); nested-candidate drop, widened across kinds (Task 3); unborn-HEAD tick reason kept (Task 3); git hardening untouched, caches never run git (Decision 21); tool processes get git-style env hygiene (Decision 19, Task 4); clippy `-D warnings` after every Rust task (Conventions).
- **Names used across tasks:** `still_same_folder(path, &str)`, `measure_alone`, `Measured::links`, `delete_counted`, `delete_moved_aside`, `SkipSet::user_only`, `apply_tick`, `Source`/`ScanCtx`/`Sources`/`SourcesNow`/`source_for`/`cleans_in_parallel`/`standard`/`projects_only`/`fake::FakeSource`, `Source::after_measure(c, m, now, age_days)`, `run_clean(cands, sources_now, stop, dry_run, on_item)`, `STOPPED`, `drop_nested`, `which`/`which_in`/`inside_a_project`/`present`/`names_with_prefixes`/`Tools`/`SystemTools`/`TOOL_TIMEOUT`, `ProcInfo`/`Processes`/`SystemProcesses`, `CacheEnv`/`CACHES`/`location`/`usable_base`/`on_network`/`platform::windows_dir`/`id_of`/`spec_for_id`/`busy_reason`/`tick_decision`/`refusal`/`CacheSource`/`clean_cache`/`run_tool`/`after_failure`, `NODE_VARS`/`PIP_VARS`/`DOTNET_VARS`, `CacheEnv::system_root`, `AppState::sources_now`, `HistoryLog::record(path, r, dry_run)`, `history_path`, `noun`/`CACHE_GROUP`/`cacheCand`.

## Opus review (2026-11-24, against `f6552c5`) and how it was folded in

The reviewer (read-only, no build) found the snippets consistent with the code (signatures, imports, `dyn Fn` coercions, the `clean.rs` sed, sysinfo 0.32.1, `proc::run`'s remove-then-set order), the tests can hold, and every step-1 behaviour listed above survives. Findings:

- **High: dotnet families missed `CORECLR_*` (native profiler DLL) and `COMPlus_*` (alias of every `DOTNET_*` runtime switch).** Added to `DOTNET_VARS`, Decision 19 and the test.
- **Medium: a mapped network drive passed the drive-letter rule.** `assess` now refuses a location whose resolved path is `\host\share\…` (`on_network`), and the tools' working folder must resolve locally too (Decision 1, Task 7).
- **Medium: a refused link row's canonical path was its target, so it could hide real rows.** Rows refused at detect time get no canonical path (Decision 26, Task 7 test).
- **Medium: a tool resolves the path by name for its whole run.** Recorded as an accepted window with reasoning; `run_tool` re-checks the folder after the tool exits and reports Failed if it was swapped (Decision 22, Task 7 test). A held handle was rejected (it can block the tool's own deletes and doesn't pin ancestors).
- **Medium: profile-root rc files (`~\.yarnrc` `yarn-path`, `~\.npmrc`) sit in the home repo.** Yarn runs with `--no-default-rc`; npm and pnpm get `npm_config_userconfig` pointed at a missing file in the Windows folder (Decision 19, Task 7 tests, Task 11 check).
- **Low: `PATH` can start with a repo's `node_modules\.bin` or a venv.** `which_in` skips such entries (Decision 3, Task 4 test).
- **Low: a lookup error read as "not installed" and led to a hand delete.** Lookup errors count as present, and the spawn's not-found falls back only if the program file is really gone (Decision 3, Tasks 4 and 7).
- **Low: leftover `*.sweep-deleting-*` folders aren't listed again.** Recorded as a known limitation (Decision 23); the reason and history line name the folder.
- **Low: the working folder came from the user-settable `SystemRoot`.** It now comes from `GetSystemWindowsDirectoryW` (Task 6).
- **Low: possible `redundant_closure` on `from_process`.** It uses a named `process_var` function.
