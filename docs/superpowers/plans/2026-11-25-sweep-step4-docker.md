# Sweep Step 4: Docker Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The Clean tab also offers Docker's reclaimable data. It covers dangling images, the build cache, unused tagged images (one row whose dialog lists the tags) and each stopped container. Sweep reads them from the local engine with the `docker` CLI and removes them with `docker` itself, one at a time, by the exact ids the user confirmed. Volumes are never touched.

**Architecture:** A new `sources/docker.rs` implements the step-2 `Source` trait. Pure parsers turn `docker context inspect` and `docker system df -v --format json` into rows. They are tested against output recorded from the owner's Docker Desktop 29.8.2 (`src-tauri/src/sources/testdata/docker/`). `DockerSource` runs the CLI through the `Tools` seam caches already use, so tests script a fake `docker`. Docker rows have no folder. `CandidateKind::Docker` rows arrive sized from Docker's own figures, and `sweep.rs` neither walks them nor folds them into folder de-duplication. The clean re-reads Docker's state, removes only what is still there of what was shown, and reports freed space as the change in Docker's own `df` totals.

**Tech Stack:** Rust 1.96, serde_json, Tauri 2.12.7; React 19, Vitest. CI (`.github/workflows/ci.yml`) runs `npm test`, `npm run build`, `cargo test`, `cargo clippy --all-targets -- -D warnings` and `npx tauri build --debug --no-bundle`.

**Spec:** `docs/superpowers/specs/2026-11-24-sweep-design.md`, sections "Docker (`sources/docker.rs`)", Defaults ("Pre-ticked", "Never pre-ticked"), Data flow ("Caches, Docker and Android are checked regardless of roots"), Clean flow (Docker items run sequentially, the confirm dialog lists Docker image tags), Error handling (detection 60 s, clean 15 min, no console window) and Testing ("Docker: parse recorded `docker system df -v` JSON; tagged images/containers never pre-ticked; image clean uses exact ids; remote context skipped"). This is build step 4 of 7. Android (5), Recycle Bin (6) and the Explore port (7) are out of scope.

**Source of truth:** `feat/sweep-step3` at `f9f55ef` (steps 1–3 finished). This plan is the first commit on `feat/sweep-step4`, branched from there, together with the recorded fixtures. If the compiler disagrees with a snippet, follow the code and keep the behaviour and the tests.

**Recorded output (2026-11-25, Docker Desktop 29.8.2, engine 29.8.2).** These facts were observed, not assumed:
- `docker context inspect` (no name) prints a JSON **array** with one object: `Name`, and `Endpoints.docker.Host` (`npipe:////./pipe/dockerDesktopLinuxEngine`). It works with the engine stopped.
- `docker system df -v --format json` prints **one JSON object** with `Images`, `Containers`, `Volumes` and `BuildCache` arrays. Every value is a **string**, sizes included, written like go-units `HumanSize` (decimal: `"333.3kB"`, `"1.31GB"`, `"0B"`, `"34B"`). Image ids are `sha256:` + 64 hex. Container ids are 64 hex. `Containers` on an image is a count as a string. Build-cache entries have `InUse` and `Shared` as `"true"`/`"false"`.
- `docker system df --format json` prints **one JSON object per line** (`Type`, `Size`, `Reclaimable`, …).
- The build cache totalled 2.242 GB, but `Reclaimable` was 53.51 kB: most entries are `Shared` with images. Images also have `UniqueSize`, which is what removing that one image frees (`node:24-alpine`: `Size` 244 MB, `UniqueSize` 333.3 kB).
- With the engine stopped, `docker system df` exits 1: `failed to connect to the docker API at npipe:////./pipe/dockerDesktopLinuxEngine…`.
- `docker rmi`/`docker rm` of an unknown id exit 1: `Error response from daemon: No such image|container: …`.
- The fixtures are the owner's real output with labels, mounts and commands blanked and project names made generic. Sizes and ids are unchanged.

**Owner rules (from `~/.claude/CLAUDE.md`):** an Opus subagent reviews this plan adversarially before building, and its findings are folded in (see the end). Another Opus review of the finished work happens before it is reported done (Task 9). Lint-only fixes get no review: verify with clippy and move on.

**Low memory:** the owner's machine is short on RAM. Every cargo command runs with `-j 2`; `tauri` builds run with `CARGO_BUILD_JOBS=2`. Docker Desktop (a WSL VM) is started only for Task 9's manual checks and stopped after.

---

## Decisions (spec gaps and ambiguities, each settled on the safe side)

1. **Local engine only, pinned.** At scan, Sweep asks `docker context inspect` for the current context. It is local only if its endpoint starts with `npipe:////./pipe/`. That is a named pipe on **this** machine (`.`); `npipe:////host/pipe/…` reaches another machine. Anything else (`tcp://`, `ssh://`, a remote pipe) gives one grey row, "Remote Docker context, skipped". Every later command passes `--context=<name>`. The row stores the name and endpoint, and the clean refuses if the current context or its endpoint changed ("Docker context changed since the scan"). A context name must look like Docker's own rule (`[a-zA-Z0-9][a-zA-Z0-9_.+-]*`), so it can't smuggle a flag.
2. **Docker runs with git's and the caches' hygiene.** The resolved absolute `docker` path comes from `PATH` (`Tools::find`, absolute entries only). It runs in the Windows folder (`platform::windows_dir`) with `NoDefaultCurrentDirectoryInExePath=1`, no console window, and below normal priority on a daily scan's threads (step 3). Every inherited `DOCKER_*` variable is removed (`DOCKER_HOST` and `DOCKER_CONTEXT` would override the pinned context; `DOCKER_CONFIG` would point at another context store). Scan and clean see the same configuration: `%USERPROFILE%\.docker`.
3. **Docker is the one source that runs a tool during a scan.** Its data lives inside Docker's VM, so the scan runs `docker context inspect` and `docker --context=X system df -v --format json`, both read-only and limited to 60 s. A test pins that `detect` runs exactly those two commands.
4. **Missing or stopped Docker.** No `docker` on `PATH` means no Docker rows at all, as with a missing cache. Docker present but the context unreadable, the engine not running, a timeout, or output Sweep can't read each give **one** grey row (`docker:engine`) with the reason: "Docker's context can't be read", "Docker not running", "Docker didn't answer within 60 s", "Docker reported something Sweep can't read". The row's size is 0, so the UI never shows it as "measuring…".
5. **Rows and their sizes.** Each row's size is what its clean can free, by Docker's own figures:
   - **Dangling images**: images with no tag at all (`Repository` and `Tag` both `<none>`) and no container. Size: the sum of their `UniqueSize`. Pre-ticked when the size is > 0.
   - **Build cache**: entries with `InUse` `"false"` **and** `Shared` `"false"`. Shared entries belong to images and a prune doesn't free them (recorded: 53.51 kB reclaimable of 2.242 GB). Size: the sum of those entries' `Size`. One row, shown only when it is > 0. Pre-ticked.
   - **Unused tagged images**: images with a repository and no container. An image listed once per tag is counted once by id. Its labels are `repo:tag`, or `repo` alone when the tag is `<none>`. Size: the sum of `UniqueSize`. One row, never pre-ticked ("Locally built images may not be pulled again").
   - **Each stopped container**: `State` `exited`, `created` or `dead`. Running, paused and restarting containers are not listed. Size: its `Size` (the writable layer). Never pre-ticked ("A stopped container's files may hold data").
   - An image whose `Containers` count can't be read counts as in use and is never offered. Any id that isn't 64 hex (images: `sha256:` + 64 hex), or any size Sweep can't read on an entry it would offer, refuses the whole Docker source with one grey row. Nothing half-read is offered.
6. **Images go by exact id, even the dangling ones.** The spec lists `docker image prune -f` for dangling images. Prune removes whatever is dangling **at clean time**, possibly more than the dialog showed (a container removed first can leave its image dangling). Sweep removes dangling images like tagged ones, `docker rmi -- <id>` per id shown, which satisfies the spec's "images are always removed by the exact ids shown in the dialog". `docker builder prune -f` stays for the build cache (spec), because cache entries have no stable id the user picks. No command ever gets `-a`, `--all`, `--force` on `rm`/`rmi`, or `-v`/`--volumes`. A test pins every argument list.
7. **Re-check right before removing.** The clean reads `docker system df -v` again. It keeps only the shown ids that are still in the same category: a container still stopped, a dangling image still dangling and unused, a tagged image still tagged and unused. Ids that went or changed category are left alone. If nothing is left, the row is Skipped ("No longer there to remove (in use, running or gone)"). An image that gained a second tag since the scan makes `docker rmi <id>` fail without `--force`; Sweep reports that as Failed/Partial and never forces.
8. **Order and progress.** Docker items run with the other one-at-a-time items, after project folders. Among themselves: stopped containers first, then images (dangling and unused), then the build cache (spec). A cache stays ahead of them in the caller's order (`sources::clean_rank`: caches 0, containers 1, images 2, build cache 3; stable sort). Each `rm`/`rmi` is its own command, 15 min limit, so failures are reported per id. The stop flag is honoured between items, as for every item.
9. **Freed** is Docker's own `system df` total (all lines summed) before minus after, never below 0 (spec). If the total can't be read before, nothing runs ("Docker can't be read right now"). If it can't be read after, 0 is claimed. All commands succeeded: Freed. Some failed: Partial with the freed bytes and the first failure ("…, and N more"). All failed and nothing freed: Failed. Docker Desktop's VHDX only shrinks after compaction. The confirm dialog says so (spec: "a note explains").
10. **A dry run** re-reads Docker's state and reports the bytes of what is still there. It runs no `rm`, `rmi` or `prune`.
11. **Rows have no folder.** `CandidateKind::Docker` rows carry `path` = `Docker (<context>): <label>` (shown in the row's tooltip and written to `history.jsonl`) and `canonical` = `""`. `sweep.rs` skips them for nested-folder dropping and for the size walk. Their size comes from `detect`, and `found` is followed by a `sized` event with that size. `after_measure` is never called for them. User path and name exclusions don't apply (`excluded_now` = false), and the row's right-click menu isn't offered (no folder to reveal, no path to exclude).
12. **Candidate model.** `Candidate` gains `docker: Option<DockerRef>` (`context`, `endpoint`, `ids`, `labels`), serialised only when present, so older `last-scan.json` files load unchanged. `ids` is what the clean may remove. `labels` is what the dialog lists (tags; a container's name).
13. **The tray reminder counts Docker** through the pre-ticked total like any row (step 3): dangling images and build cache when pre-ticked.

---

## File map

Rust (`src-tauri/src/`):

| File | Status | Responsibility |
|---|---|---|
| `sources/docker.rs` | create | Parsers (`parse_size`, `local_context`, `rows`, `total`), `DockerSource` (detect, tick, re-check, clean), `clean_rank` |
| `sources/testdata/docker/*` | create (with this plan) | Recorded `context-inspect.json`, `df-v.json`, `df.jsonl` |
| `sources/mod.rs` | modify | `pub mod docker`, registered in `standard`, kind list, `clean_rank` |
| `model.rs` | modify | `CandidateKind::Docker`, `has_folder`, `DockerRef`, `Candidate.docker` |
| `proc.rs` | modify | `exit_text` and `last_line` move here from `caches.rs` (shared) |
| `sources/caches.rs` | modify | Uses the moved helpers; `Candidate` literals gain `docker: None` |
| `defaults.rs` | modify | Docker tick rule |
| `sweep.rs` | modify | Docker rows: no nesting check, no walk, `sized` from detect |
| `clean.rs` | modify | One-at-a-time items sorted by `clean_rank` |
| every other `Candidate { … }` literal | modify | `docker: None` |

Frontend (`src/`): `api.ts` (kind, `DockerRef`), `clean/grouping.ts` (Docker group), `clean/CandidateList.tsx` (Docker rows named by label), `clean/CleanView.tsx` (no context menu for Docker rows; summary label), `clean/ConfirmDialog.tsx` (Docker list with tags, explanation), `clean/testData.ts` (`dockerCand`), tests beside them.

Docs: `README.md`.

**Conventions for every task:**
- Run Rust commands from `src-tauri/`, frontend commands from the repo root.
- `cargo test -j 2` and `cargo clippy -j 2 --all-targets -- -D warnings` must pass before every Rust commit.
- Items added before a later task uses them: mark exactly the items clippy names `#[cfg_attr(not(test), allow(dead_code))] // step 4: used from Task N`. Task 6 removes every mark (`grep -rn "step 4: used from" src` prints nothing).
- Tests never run the real `docker`: `DockerSource` tests use a scripted fake, and nothing in tests calls `detect` on `sources::standard`.

**Safety conventions (unchanged from steps 1–3, plus this step's):**
- Every step 1–3 safety test stays, with every assertion. The only edits to existing tests: `Candidate` literals gain `docker: None`, and `one_source_per_kind`'s kind list gains `Docker`.
- Nothing but `docker rm -- <id>`, `docker rmi -- <id>` and `docker builder prune -f` ever removes Docker data, each pinned with `--context=<name>`. Volumes never.

---

### Task 0: Branch

- [ ] **Step 1:** From `feat/sweep-step3` at `f9f55ef` with a clean tree: `git switch -c feat/sweep-step4`. Commit this plan and `src-tauri/src/sources/testdata/docker/` (`docs: implementation plan for Sweep step 4 (Docker)`).

---

### Task 1: Model: the Docker kind and `DockerRef`

**Files:** `src-tauri/src/model.rs`, every `Candidate { … }` literal the compiler names.

- [ ] **Step 1: Failing tests** (in `model.rs`'s `tests`)

```rust
    #[test]
    fn the_docker_kind_serializes_and_has_no_folder() {
        assert_eq!(serde_json::to_string(&CandidateKind::Docker).unwrap(), "\"docker\"");
        assert!(!CandidateKind::Docker.has_folder());
        assert!(CandidateKind::ProjectFolder.has_folder() && CandidateKind::Cache.has_folder());
    }

    #[test]
    fn docker_details_are_written_only_for_docker_rows() {
        let json = r#"{"scanId":"s","startedAt":1,"finishedAt":2,"candidates":[{"id":"C:\\p\\node_modules","kind":"projectFolder","path":"C:\\p\\node_modules","folder":"node_modules","project":"C:\\p","size":10,"badge":"clean","lastTouched":1,"eligible":true,"reason":null,"note":null,"preTicked":true,"tickReason":null,"canonical":"C:\\p\\node_modules"}],"skippedDirs":0,"cancelled":false}"#;
        let r: ScanResult = serde_json::from_str(json).unwrap();
        assert_eq!(r.candidates[0].docker, None);
        let back = serde_json::to_string(&r.candidates[0]).unwrap();
        assert!(!back.contains("docker"), "{back}");
        let mut c = r.candidates[0].clone();
        c.docker = Some(DockerRef {
            context: "desktop-linux".into(),
            endpoint: "npipe:////./pipe/x".into(),
            ids: vec!["a".into()],
            labels: vec!["node:24".into()],
        });
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains(r#""docker":{"context":"desktop-linux","endpoint":"npipe:////./pipe/x","ids":["a"],"labels":["node:24"]}"#), "{json}");
    }
```

Run `cargo test -j 2 model::tests`. Expected: fails to compile (no `Docker`, `has_folder`, `DockerRef`, `docker`).

- [ ] **Step 2: Implement**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CandidateKind {
    ProjectFolder,
    /// A tool's global cache at a fixed location (`sources::caches`).
    Cache,
    /// Docker data on the local engine (`sources::docker`): no folder.
    Docker,
}

impl CandidateKind {
    /// Is the candidate a folder on disk (walked, sized, de-duplicated by
    /// folder)? Docker rows are sized from Docker's own figures.
    pub fn has_folder(self) -> bool {
        self != CandidateKind::Docker
    }
}

/// A Docker row's engine, and exactly what the confirm dialog showed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerRef {
    /// The context every command is pinned to, and its endpoint at scan time.
    pub context: String,
    pub endpoint: String,
    /// What the clean may remove: image or container ids (none for the
    /// build cache).
    pub ids: Vec<String>,
    /// What the dialog lists: image tags, or the container's name.
    pub labels: Vec<String>,
}
```

Update the doc comment on `Candidate` to say a Docker row's `id` is `docker:<what>` and its `path` is a label, not a folder. Add the field last in `Candidate`:

```rust
    /// Docker rows only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker: Option<DockerRef>,
```

Add `docker: None,` to every `Candidate { … }` literal the compiler names (`caches.rs` `build` and its tests, `project.rs` `build_candidate`, `defaults.rs`, `reminder.rs`, `clean_cmds.rs`, `sweep.rs` and `clean.rs` tests, …). Literals written as `Candidate { x, ..other }` need nothing.

In `sources/mod.rs` `one_source_per_kind`, the exhaustive match stops compiling. Make it list the new kind, and the `all` list too:

```rust
    match CandidateKind::ProjectFolder {
        CandidateKind::ProjectFolder | CandidateKind::Cache | CandidateKind::Docker => {}
    }
    [CandidateKind::ProjectFolder, CandidateKind::Cache, CandidateKind::Docker]
```

`every_kind_has_exactly_one_standard_source` now fails (no Docker source yet). Mark it `#[ignore = "step 4: Docker source joins in Task 4"]` until Task 4.

- [ ] **Step 3:** `cargo test -j 2`, clippy. Commit `feat(model): Docker kind and DockerRef`.

---

### Task 2: Shared output helpers

**Files:** `src-tauri/src/proc.rs`, `src-tauri/src/sources/caches.rs`.

- [ ] **Step 1:** Move `exit_text` and `last_line` (with their doc comments) from `caches.rs` to `proc.rs` as `pub fn`. In `caches.rs`, import them (`use crate::proc::{exit_text, last_line, …}`). No behaviour change. Move any test of them with them (if there are none, add to `proc.rs`'s tests):

```rust
    #[test]
    fn last_line_and_exit_text_read_like_before() {
        assert_eq!(last_line(b"first\r\n\r\nError: nope  \r\n\r\n"), "Error: nope");
        assert_eq!(last_line(b""), "no message");
        assert_eq!(last_line("x".repeat(300).as_bytes()).len(), 200);
        assert_eq!(exit_text(Some(1)), "exit code 1");
        assert_eq!(exit_text(None), "no exit code");
    }
```

- [ ] **Step 2:** `cargo test -j 2`, clippy. Commit `refactor(proc): share exit_text and last_line`.

---

### Task 3: Docker parsers

**Files:** Create `src-tauri/src/sources/docker.rs` (parsers and their tests only). In `sources/mod.rs` add `pub mod docker;`.

- [ ] **Step 1: Tests first** (the functions as `todo!()`).

```rust
//! Docker's reclaimable data (spec: Docker): dangling images, the build
//! cache, unused tagged images and stopped containers. Read from, and
//! removed by, the `docker` CLI, only on a local engine (Docker Desktop's
//! named pipe). Volumes are never touched.

use std::collections::BTreeMap;

use serde::Deserialize;

const NONE: &str = "<none>";
/// Container states that mean "stopped" (not running, paused or restarting).
const STOPPED: &[&str] = &["exited", "created", "dead"];
pub const UNREADABLE: &str = "Docker reported something Sweep can't read";
const BAD_CONTEXT: &str = "Docker's context can't be read";
/// A named pipe on this machine (`.`); `npipe:////host/...` is another one.
const LOCAL_PIPE: &str = "npipe:////./pipe/";

/// An image Sweep may offer: its id, the tags it is known by, and what
/// removing it frees (`UniqueSize`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub id: String,
    pub labels: Vec<String>,
    pub bytes: u64,
}

/// One row Sweep may offer, by Docker's own figures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Container { id: String, name: String, image: String, bytes: u64 },
    Dangling(Vec<Image>),
    Unused(Vec<Image>),
    BuildCache { bytes: u64 },
}

/// Docker's sizes ("333.3kB", "1.31GB", "0B"): decimal units, as go-units
/// `HumanSize` writes them. `None` for anything else.
pub fn parse_size(s: &str) -> Option<u64> {
    todo!()
}

/// `sha256:` + 64 hex (images) or 64 hex (containers): never a flag.
fn valid_id(s: &str) -> bool {
    todo!()
}

/// Docker's own rule for context names: never a flag, never a path.
fn valid_context(s: &str) -> bool {
    todo!()
}

/// From `docker context inspect`: the current context's name and endpoint,
/// if the engine is on this machine.
pub fn local_context(json: &[u8]) -> Result<(String, String), String> {
    todo!()
}

/// From `docker system df -v --format json`: what Sweep may offer.
pub fn rows(json: &[u8]) -> Result<Vec<Row>, String> {
    todo!()
}

/// From `docker system df --format json`: Docker's whole total (every
/// line's `Size`). `None` if any line can't be read.
pub fn total(jsonl: &[u8]) -> Option<u64> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTEXT: &[u8] = include_bytes!("testdata/docker/context-inspect.json");
    const DF_V: &[u8] = include_bytes!("testdata/docker/df-v.json");
    const DF: &[u8] = include_bytes!("testdata/docker/df.jsonl");

    const IMG: &str = "sha256:a34ab6d7f6f4813f4d0c5469d74685604b962fbdbf5793a7bc7b4998ecb867c8";

    fn hex(n: u8) -> String {
        format!("{n:x}").repeat(64)
    }

    fn df(images: &str, containers: &str, cache: &str) -> Vec<u8> {
        format!(r#"{{"Images":[{images}],"Containers":[{containers}],"Volumes":null,"BuildCache":[{cache}]}}"#).into_bytes()
    }

    fn image(id: &str, repo: &str, tag: &str, containers: &str, unique: &str) -> String {
        format!(r#"{{"Containers":"{containers}","ID":"{id}","Repository":"{repo}","Tag":"{tag}","Size":"9GB","SharedSize":"0B","UniqueSize":"{unique}"}}"#)
    }

    fn container(id: &str, name: &str, state: &str, size: &str) -> String {
        format!(r#"{{"ID":"{id}","Names":"{name}","Image":"img:1","State":"{state}","Size":"{size}"}}"#)
    }

    #[test]
    fn sizes_read_like_docker_writes_them() {
        assert_eq!(parse_size("0B"), Some(0));
        assert_eq!(parse_size("34B"), Some(34));
        assert_eq!(parse_size("333.3kB"), Some(333_300));
        assert_eq!(parse_size("1.31GB"), Some(1_310_000_000));
        assert_eq!(parse_size("2.242GB"), Some(2_242_000_000));
        assert_eq!(parse_size("1.5TB"), Some(1_500_000_000_000));
        for bad in ["", "N/A", "12", "1.2 GB", "-1MB", "1.2GiB", "GB", "1e3kB"] {
            assert_eq!(parse_size(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_recorded_desktop_context_is_local() {
        assert_eq!(
            local_context(CONTEXT).unwrap(),
            ("desktop-linux".to_string(), "npipe:////./pipe/dockerDesktopLinuxEngine".to_string())
        );
    }

    #[test]
    fn remote_contexts_are_skipped() {
        let ctx = |host: &str| format!(r#"[{{"Name":"x","Endpoints":{{"docker":{{"Host":"{host}"}}}}}}]"#);
        for host in ["tcp://10.0.0.5:2376", "ssh://me@box", "npipe:////buildbox/pipe/docker_engine", "unix:///var/run/docker.sock"] {
            assert_eq!(local_context(ctx(host).as_bytes()), Err("Remote Docker context, skipped".to_string()), "{host}");
        }
    }

    #[test]
    fn odd_context_answers_are_refused() {
        let ctx = |name: &str| format!(r#"[{{"Name":"{name}","Endpoints":{{"docker":{{"Host":"npipe:////./pipe/x"}}}}}}]"#);
        assert!(local_context(ctx("desktop-linux").as_bytes()).is_ok());
        for name in ["-H", "--host=tcp://x", "", "a b", r"..\x"] {
            assert!(local_context(ctx(name).as_bytes()).is_err(), "{name:?}");
        }
        assert!(local_context(b"[]").is_err(), "no context");
        assert!(local_context(b"not json").is_err());
        let two = format!("[{0},{0}]", &ctx("a")[1..ctx("a").len() - 1]);
        assert!(local_context(two.as_bytes()).is_err(), "more than one");
    }

    #[test]
    fn the_recorded_engine_gives_its_rows() {
        let rows = rows(DF_V).unwrap();
        let containers: Vec<_> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Container { name, bytes, .. } => Some((name.as_str(), *bytes)),
                _ => None,
            })
            .collect();
        assert_eq!(
            containers,
            [
                ("demo-mysql", 32_800),
                ("demo-firebase-1", 5_120_000),
                ("web-auth-test-1", 36_900),
                ("web-firestore-1", 20_500_000),
                ("web-auth-e2e-1", 36_900),
            ]
        );
        assert!(rows.contains(&Row::Unused(vec![Image {
            id: IMG.into(),
            labels: vec!["node:24-alpine".into()],
            bytes: 333_300,
        }])));
        // Shared entries belong to images: only the rest is reclaimable.
        assert!(rows.contains(&Row::BuildCache { bytes: 53_560 }));
        assert!(!rows.iter().any(|r| matches!(r, Row::Dangling(_))), "none recorded");
        assert_eq!(rows.len(), 7);
    }

    #[test]
    fn dangling_and_unused_images_are_told_apart_and_used_ones_left_out() {
        let json = df(
            &[
                image(&format!("sha256:{}", hex(1)), NONE, NONE, "0", "1.5GB"),
                image(&format!("sha256:{}", hex(2)), NONE, NONE, "1", "2GB"),
                image(&format!("sha256:{}", hex(3)), "app", "v1", "0", "10MB"),
                image(&format!("sha256:{}", hex(3)), "app", "latest", "0", "10MB"),
                image(&format!("sha256:{}", hex(4)), "digest-only", NONE, "0", "1kB"),
                image(&format!("sha256:{}", hex(5)), "busy", "1", "2", "5GB"),
                image(&format!("sha256:{}", hex(6)), "odd", "1", "many", "5GB"),
            ]
            .join(","),
            "",
            "",
        );
        let rows = rows(&json).unwrap();
        assert_eq!(
            rows,
            [
                Row::Dangling(vec![Image { id: format!("sha256:{}", hex(1)), labels: vec![], bytes: 1_500_000_000 }]),
                Row::Unused(vec![
                    Image {
                        id: format!("sha256:{}", hex(3)),
                        labels: vec!["app:v1".into(), "app:latest".into()],
                        bytes: 10_000_000,
                    },
                    Image { id: format!("sha256:{}", hex(4)), labels: vec!["digest-only".into()], bytes: 1_000 },
                ]),
            ],
            "an image listed per tag counts once; one in use, or with an unreadable count, is never offered"
        );
    }

    #[test]
    fn only_stopped_containers_are_offered() {
        let json = df(
            "",
            &[
                container(&hex(1), "a", "exited", "1kB"),
                container(&hex(2), "b", "running", "1kB"),
                container(&hex(3), "c", "created", "0B"),
                container(&hex(4), "d", "paused", "1kB"),
                container(&hex(5), "e", "dead", "2kB"),
                container(&hex(6), "f", "restarting", "1kB"),
            ]
            .join(","),
            "",
        );
        let names: Vec<String> = rows(&json)
            .unwrap()
            .into_iter()
            .filter_map(|r| match r {
                Row::Container { name, .. } => Some(name),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["a", "c", "e"]);
    }

    #[test]
    fn no_reclaimable_build_cache_means_no_row() {
        let shared = r#"{"InUse":"false","Shared":"true","Size":"2GB"}"#;
        let used = r#"{"InUse":"true","Shared":"false","Size":"1GB"}"#;
        assert_eq!(rows(&df("", "", &[shared, used].join(","))).unwrap(), []);
        assert_eq!(rows(br#"{"Images":null,"Containers":null,"Volumes":null,"BuildCache":null}"#).unwrap(), []);
    }

    #[test]
    fn anything_unreadable_refuses_the_whole_source() {
        let bad_id = df(&image("sha256:123", "app", "1", "0", "1kB"), "", "");
        let bad_size = df(&image(&format!("sha256:{}", hex(1)), "app", "1", "0", "lots"), "", "");
        let bad_container = df("", &container("--all", "x", "exited", "1kB"), "");
        let bad_cache = df("", "", r#"{"InUse":"false","Shared":"false","Size":"?"}"#);
        for json in [bad_id, bad_size, bad_container, bad_cache, b"{".to_vec(), b"[]".to_vec()] {
            assert_eq!(rows(&json), Err(UNREADABLE.to_string()), "{}", String::from_utf8_lossy(&json));
        }
        // A running container's odd size doesn't matter: it is never offered.
        assert!(rows(&df("", &container(&hex(1), "x", "running", "?"), "")).is_ok());
    }

    #[test]
    fn the_recorded_total_sums_every_line() {
        assert_eq!(total(DF), Some(7_581_170_000));
        assert_eq!(total(b""), None);
        assert_eq!(total(b"{\"Size\":\"1GB\"}\n{\"Size\":\"x\"}\n"), None);
        assert_eq!(total(b"{\"Size\":\"1GB\"}\r\n\r\n{\"Size\":\"1kB\"}\r\n"), Some(1_000_001_000));
    }
}
```

Run `cargo test -j 2 docker::`. Expected: fail (`not yet implemented`).

- [ ] **Step 2: Implement**

```rust
pub fn parse_size(s: &str) -> Option<u64> {
    let unit_at = s.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (num, unit) = s.split_at(unit_at);
    if num.is_empty() {
        return None;
    }
    let n: f64 = num.parse().ok()?;
    let mult = match unit {
        "B" => 1e0,
        "kB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "PB" => 1e15,
        _ => return None,
    };
    let v = (n * mult).round();
    (v.is_finite() && v >= 0.0 && v < u64::MAX as f64).then_some(v as u64)
}

fn valid_id(s: &str) -> bool {
    let hex = s.strip_prefix("sha256:").unwrap_or(s);
    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_context(s: &str) -> bool {
    s.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
}

#[derive(Deserialize)]
struct ContextInfo {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Endpoints")]
    endpoints: Endpoints,
}

#[derive(Deserialize)]
struct Endpoints {
    docker: Endpoint,
}

#[derive(Deserialize)]
struct Endpoint {
    #[serde(rename = "Host")]
    host: String,
}

pub fn local_context(json: &[u8]) -> Result<(String, String), String> {
    let v: Vec<ContextInfo> = serde_json::from_slice(json).map_err(|_| BAD_CONTEXT.to_string())?;
    let [c] = v.as_slice() else { return Err(BAD_CONTEXT.into()) };
    if !valid_context(&c.name) {
        return Err(BAD_CONTEXT.into());
    }
    if !c.endpoints.docker.host.starts_with(LOCAL_PIPE) {
        return Err("Remote Docker context, skipped".into());
    }
    Ok((c.name.clone(), c.endpoints.docker.host.clone()))
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Df {
    #[serde(default)]
    images: Option<Vec<DfImage>>,
    #[serde(default)]
    containers: Option<Vec<DfContainer>>,
    #[serde(default)]
    build_cache: Option<Vec<DfBuild>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DfImage {
    #[serde(rename = "ID")]
    id: String,
    repository: String,
    tag: String,
    containers: String,
    unique_size: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DfContainer {
    #[serde(rename = "ID")]
    id: String,
    names: String,
    image: String,
    state: String,
    size: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DfBuild {
    in_use: String,
    shared: String,
    size: String,
}

pub fn rows(json: &[u8]) -> Result<Vec<Row>, String> {
    let bad = || UNREADABLE.to_string();
    let df: Df = serde_json::from_slice(json).map_err(|_| bad())?;
    let mut out = Vec::new();

    for c in df.containers.unwrap_or_default() {
        if !STOPPED.contains(&c.state.as_str()) {
            continue;
        }
        if !valid_id(&c.id) || c.id.starts_with("sha256:") {
            return Err(bad());
        }
        let bytes = parse_size(&c.size).ok_or_else(bad)?;
        out.push(Row::Container { id: c.id, name: c.names, image: c.image, bytes });
    }

    // `df -v` lists an image once per tag, with the same id: one entry each.
    struct Seen {
        labels: Vec<String>,
        bytes: u64,
        used: bool,
        dangling: bool,
    }
    let mut images: BTreeMap<String, Seen> = BTreeMap::new();
    for i in df.images.unwrap_or_default() {
        if !(valid_id(&i.id) && i.id.starts_with("sha256:")) {
            return Err(bad());
        }
        let bytes = parse_size(&i.unique_size).ok_or_else(bad)?;
        // A count Sweep can't read is in use: never offered.
        let used = i.containers.parse::<u64>().map_or(true, |n| n > 0);
        let dangling = i.repository == NONE && i.tag == NONE;
        let e = images.entry(i.id).or_insert(Seen { labels: vec![], bytes, used, dangling });
        e.used |= used;
        e.dangling &= dangling;
        if !dangling {
            e.labels.push(if i.tag == NONE { i.repository } else { format!("{}:{}", i.repository, i.tag) });
        }
    }
    let (mut dangling, mut unused) = (Vec::new(), Vec::new());
    for (id, s) in images.into_iter().filter(|(_, s)| !s.used) {
        let img = Image { id, labels: s.labels, bytes: s.bytes };
        if s.dangling {
            dangling.push(img);
        } else {
            unused.push(img);
        }
    }
    if !dangling.is_empty() {
        out.push(Row::Dangling(dangling));
    }
    if !unused.is_empty() {
        out.push(Row::Unused(unused));
    }

    let mut cache = 0u64;
    for b in df.build_cache.unwrap_or_default() {
        let size = parse_size(&b.size).ok_or_else(bad)?;
        // Shared entries belong to images; in-use ones a running build holds.
        if b.in_use == "false" && b.shared == "false" {
            cache = cache.saturating_add(size);
        }
    }
    if cache > 0 {
        out.push(Row::BuildCache { bytes: cache });
    }
    Ok(out)
}

#[derive(Deserialize)]
struct DfLine {
    #[serde(rename = "Size")]
    size: String,
}

pub fn total(jsonl: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(jsonl).ok()?;
    let mut sum = 0u64;
    let mut any = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let l: DfLine = serde_json::from_str(line).ok()?;
        sum = sum.saturating_add(parse_size(&l.size)?);
        any = true;
    }
    any.then_some(sum)
}
```

Note: the recorded fixture's container order (`demo-mysql` first) is the order `rows` keeps. Images come out sorted by id (`BTreeMap`), which the tests assume.

- [ ] **Step 3:** `cargo test -j 2`, clippy (mark what clippy names `// step 4: used from Task 4`). Commit `feat(docker): parse Docker's context and disk usage`.

---

### Task 4: `DockerSource`: detect and tick

**Files:** `src-tauri/src/sources/docker.rs`, `src-tauri/src/sources/mod.rs`, `src-tauri/src/defaults.rs`.

- [ ] **Step 1: Failing tests** (append to `docker.rs`'s `tests`; add `use crate::model::CandidateKind; use crate::proc::{Output, ProcError, Tools}; use std::path::{Path, PathBuf}; use std::sync::{Arc, Mutex}; use std::sync::atomic::AtomicBool; use crate::sources::{ScanCtx, Source}; use crate::sources::project::WalkStats;`)

```rust
    type Answer = dyn Fn(&[String]) -> Result<Output, ProcError> + Send + Sync;

    /// A scripted `docker`: answers by arguments, records every call.
    struct FakeDocker {
        installed: bool,
        answer: Box<Answer>,
        calls: Arc<Mutex<Vec<(Vec<String>, PathBuf, Vec<String>)>>>,
    }

    impl Tools for FakeDocker {
        fn find(&self, name: &str) -> Option<PathBuf> {
            (self.installed && name == "docker").then(|| PathBuf::from(r"C:\fake\docker.exe"))
        }
        fn run_for(
            &self,
            _program: &Path,
            args: &[String],
            cwd: &Path,
            _env: &[(&str, &str)],
            remove_prefixes: &[&str],
            _timeout: std::time::Duration,
        ) -> Result<Output, ProcError> {
            self.calls.lock().unwrap().push((
                args.to_vec(),
                cwd.to_path_buf(),
                remove_prefixes.iter().map(|s| s.to_string()).collect(),
            ));
            (self.answer)(args)
        }
    }

    fn ok(stdout: &[u8]) -> Result<Output, ProcError> {
        Ok(Output { code: Some(0), stdout: stdout.to_vec(), stderr: vec![] })
    }

    fn fail(stderr: &str) -> Result<Output, ProcError> {
        Ok(Output { code: Some(1), stdout: vec![], stderr: stderr.as_bytes().to_vec() })
    }

    type Calls = Arc<Mutex<Vec<(Vec<String>, PathBuf, Vec<String>)>>>;

    fn source(answer: impl Fn(&[String]) -> Result<Output, ProcError> + Send + Sync + 'static) -> (DockerSource, Calls) {
        let calls = Calls::default();
        let tools = FakeDocker { installed: true, answer: Box::new(answer), calls: calls.clone() };
        (DockerSource::new(Box::new(tools), Some(PathBuf::from(r"C:\Windows"))), calls)
    }

    /// The recorded engine: context, `df -v`, and the totals.
    fn recorded(args: &[String]) -> Result<Output, ProcError> {
        match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            [_, "system", "df", "-v", "--format", "json"] => ok(DF_V),
            [_, "system", "df", "--format", "json"] => ok(DF),
            _ => ok(b""),
        }
    }

    fn detect(src: &DockerSource) -> Vec<Candidate> {
        let stats = WalkStats::default();
        let cancel = AtomicBool::new(false);
        let ctx = ScanCtx { now: 1_800_000_000, age_days: 30, cancel: &cancel, stats: &stats };
        let out = Mutex::new(Vec::new());
        src.detect(&ctx, &|c| out.lock().unwrap().push(c));
        out.into_inner().unwrap()
    }

    #[test]
    fn no_docker_no_rows() {
        let calls = Calls::default();
        let tools = FakeDocker { installed: false, answer: Box::new(recorded), calls: calls.clone() };
        let src = DockerSource::new(Box::new(tools), Some(PathBuf::from(r"C:\Windows")));
        assert!(detect(&src).is_empty());
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn the_recorded_engine_is_offered_with_the_spec_ticks() {
        let (src, _) = source(recorded);
        let rows = detect(&src);
        assert_eq!(rows.len(), 7);
        for c in &rows {
            assert_eq!(c.kind, CandidateKind::Docker);
            assert_eq!(c.project, GROUP);
            assert!(c.eligible, "{}", c.id);
            assert!(c.size.is_some(), "sized at detect: {}", c.id);
            assert_eq!(c.canonical, "", "no folder");
            let d = c.docker.as_ref().unwrap();
            assert_eq!((d.context.as_str(), d.endpoint.as_str()), ("desktop-linux", "npipe:////./pipe/dockerDesktopLinuxEngine"));
        }
        let by = |id: &str| rows.iter().find(|c| c.id == id).unwrap_or_else(|| panic!("{id}"));
        let cache = by(BUILD_CACHE_ID);
        assert!(cache.pre_ticked, "build cache starts ticked");
        assert_eq!(cache.size, Some(53_560));
        let unused = by(UNUSED_ID);
        assert!(!unused.pre_ticked);
        assert_eq!(unused.tick_reason.as_deref(), Some("Locally built images may not be pulled again"));
        assert_eq!(unused.docker.as_ref().unwrap().labels, ["node:24-alpine"]);
        assert_eq!(unused.docker.as_ref().unwrap().ids, [IMG]);
        let mysql = rows.iter().find(|c| c.folder == "demo-mysql").unwrap();
        assert_eq!(mysql.id, format!("{CONTAINER_PREFIX}21754f358af27f1a4e15ede2a728ce398fac4ffd3800cecf5e1743853e38db15"));
        assert!(!mysql.pre_ticked);
        assert_eq!(mysql.tick_reason.as_deref(), Some("A stopped container's files may hold data"));
        assert_eq!(mysql.path, "Docker (desktop-linux): demo-mysql");
    }

    #[test]
    fn dangling_images_start_ticked() {
        let json = df(&image(&format!("sha256:{}", hex(1)), NONE, NONE, "0", "1GB"), "", "");
        let (src, _) = source(move |args| match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            _ => ok(&json),
        });
        let rows = detect(&src);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, DANGLING_ID);
        assert!(rows[0].pre_ticked);
    }

    #[test]
    fn detect_only_reads_and_every_command_is_pinned_and_clean() {
        let (src, calls) = source(recorded);
        detect(&src);
        let calls = calls.lock().unwrap();
        let args: Vec<Vec<&str>> = calls.iter().map(|(a, _, _)| a.iter().map(String::as_str).collect()).collect();
        assert_eq!(
            args,
            [vec!["context", "inspect"], vec!["--context=desktop-linux", "system", "df", "-v", "--format", "json"]],
            "a scan reads; it never removes"
        );
        for (_, cwd, removed) in calls.iter() {
            assert_eq!(cwd, Path::new(r"C:\Windows"));
            assert_eq!(removed, &["DOCKER_"]);
        }
    }

    #[test]
    fn a_stopped_engine_or_remote_context_is_one_grey_row() {
        let cases: [(Box<Answer>, &str); 4] = [
            (
                Box::new(|a: &[String]| if a[0] == "context" { ok(CONTEXT) } else { fail("failed to connect to the docker API") }),
                "Docker not running",
            ),
            (
                Box::new(|_: &[String]| ok(br#"[{"Name":"box","Endpoints":{"docker":{"Host":"ssh://me@box"}}}]"#)),
                "Remote Docker context, skipped",
            ),
            (Box::new(|_: &[String]| fail("context not found")), "Docker's context can't be read"),
            (
                Box::new(|a: &[String]| if a[0] == "context" { ok(CONTEXT) } else { Err(ProcError::TimedOut) }),
                "Docker didn't answer within 60 s",
            ),
        ];
        for (answer, reason) in cases {
            let calls = Calls::default();
            let tools = FakeDocker { installed: true, answer, calls };
            let src = DockerSource::new(Box::new(tools), Some(PathBuf::from(r"C:\Windows")));
            let rows = detect(&src);
            assert_eq!(rows.len(), 1, "{reason}");
            let c = &rows[0];
            assert_eq!(c.id, ENGINE_ID);
            assert!(!c.eligible && !c.pre_ticked);
            assert_eq!(c.reason.as_deref(), Some(reason));
            assert_eq!(c.size, Some(0), "never shown as measuring");
        }
    }

    #[test]
    fn no_safe_folder_means_nothing_runs() {
        let calls = Calls::default();
        let tools = FakeDocker { installed: true, answer: Box::new(recorded), calls: calls.clone() };
        let src = DockerSource::new(Box::new(tools), None);
        let rows = detect(&src);
        assert_eq!(rows[0].reason.as_deref(), Some("Can't find a safe folder to run docker in"));
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_cancelled_scan_runs_nothing() {
        let (src, calls) = source(recorded);
        let stats = WalkStats::default();
        let cancel = AtomicBool::new(true);
        let ctx = ScanCtx { now: 0, age_days: 30, cancel: &cancel, stats: &stats };
        src.detect(&ctx, &|_| panic!("nothing found"));
        assert!(calls.lock().unwrap().is_empty());
    }
```

In `defaults.rs`'s tests add:

```rust
    #[test]
    fn docker_ticks_follow_the_spec() {
        use crate::sources::docker::{BUILD_CACHE_ID, CONTAINER_PREFIX, DANGLING_ID, UNUSED_ID};
        let row = |id: &str, size: u64| Candidate {
            id: id.into(),
            kind: CandidateKind::Docker,
            size: Some(size),
            badge: GitBadge::NotApplicable,
            last_touched: None,
            ..cand("x", GitBadge::NotApplicable, 0, true)
        };
        assert!(pre_ticked(&row(DANGLING_ID, 1), NOW, 30));
        assert!(pre_ticked(&row(BUILD_CACHE_ID, 1), NOW, 30));
        assert!(!pre_ticked(&row(BUILD_CACHE_ID, 0), NOW, 30), "nothing to free");
        assert!(!pre_ticked(&row(UNUSED_ID, 1 << 40), NOW, 30), "never");
        assert!(!pre_ticked(&row(&format!("{CONTAINER_PREFIX}abc"), 1 << 40), NOW, 30), "never");
        assert!(!pre_ticked(&row("docker:other", 1), NOW, 30));
    }
```

Run `cargo test -j 2 docker:: defaults::`. Expected: fails to compile (`DockerSource`, ids).

- [ ] **Step 2: Implement** (in `docker.rs`, above `#[cfg(test)]`; extend the imports)

```rust
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::{ScanCtx, Source};
use crate::defaults;
use crate::git::GitBadge;
use crate::model::{Candidate, CandidateKind, CleanOutcome, DockerRef};
use crate::proc::{Output, ProcError, SystemTools, Tools};
use crate::size::Measured;

pub const GROUP: &str = "Docker";
/// Detection commands (spec: 60 s).
pub const DETECT_TIMEOUT: Duration = Duration::from_secs(60);
/// Inherited variables that could point docker elsewhere (`DOCKER_HOST`,
/// `DOCKER_CONTEXT`, `DOCKER_CONFIG`, …): removed for every run.
const DOCKER_VARS: &[&str] = &["DOCKER_"];
const ENV: &[(&str, &str)] = &[("NoDefaultCurrentDirectoryInExePath", "1")];

pub const ENGINE_ID: &str = "docker:engine";
pub const DANGLING_ID: &str = "docker:dangling-images";
pub const UNUSED_ID: &str = "docker:unused-images";
pub const BUILD_CACHE_ID: &str = "docker:build-cache";
pub const CONTAINER_PREFIX: &str = "docker:container:";

/// `docker` and the local context every command is pinned to (Decision 1).
struct Engine {
    docker: PathBuf,
    cwd: PathBuf,
    context: String,
    endpoint: String,
}

/// Docker's dangling images, build cache, unused tagged images and stopped
/// containers on the local engine.
pub struct DockerSource {
    tools: Box<dyn Tools>,
    /// Where docker runs: the Windows folder (admin-owned, no project or
    /// config files Sweep doesn't control).
    cwd: Option<PathBuf>,
}

impl DockerSource {
    pub fn new(tools: Box<dyn Tools>, cwd: Option<PathBuf>) -> Self {
        DockerSource { tools, cwd }
    }

    pub fn standard() -> Self {
        DockerSource::new(Box::new(SystemTools), crate::platform::windows_dir())
    }

    fn run(&self, docker: &Path, cwd: &Path, args: &[String], timeout: Duration) -> Result<Output, ProcError> {
        self.tools.run_for(docker, args, cwd, ENV, DOCKER_VARS, timeout)
    }

    /// `Ok(None)`: docker isn't installed. `Err`: why Docker can't be used.
    fn engine(&self) -> Result<Option<Engine>, String> {
        let Some(docker) = self.tools.find("docker") else { return Ok(None) };
        let cwd = self.cwd.clone().ok_or("Can't find a safe folder to run docker in")?;
        let args = ["context".to_string(), "inspect".to_string()];
        let out = match self.run(&docker, &cwd, &args, DETECT_TIMEOUT) {
            Ok(o) if o.code == Some(0) => o,
            _ => return Err(BAD_CONTEXT.into()),
        };
        let (context, endpoint) = local_context(&out.stdout)?;
        Ok(Some(Engine { docker, cwd, context, endpoint }))
    }

    /// `docker --context=<pinned> <args>`.
    fn docker(&self, e: &Engine, args: &[&str], timeout: Duration) -> Result<Output, ProcError> {
        let mut a = vec![format!("--context={}", e.context)];
        a.extend(args.iter().map(|s| s.to_string()));
        self.run(&e.docker, &e.cwd, &a, timeout)
    }

    fn read_rows(&self, e: &Engine) -> Result<Vec<Row>, String> {
        match self.docker(e, &["system", "df", "-v", "--format", "json"], DETECT_TIMEOUT) {
            Ok(o) if o.code == Some(0) => rows(&o.stdout),
            Ok(_) => Err("Docker not running".into()),
            Err(ProcError::TimedOut) => Err("Docker didn't answer within 60 s".into()),
            Err(err) => Err(format!("docker {err}")),
        }
    }
}

/// The one grey row when Docker can't be used (Decision 4).
fn refused(reason: String) -> Candidate {
    Candidate {
        id: ENGINE_ID.into(),
        kind: CandidateKind::Docker,
        path: "Docker".into(),
        folder: "Docker".into(),
        project: GROUP.into(),
        size: Some(0),
        badge: GitBadge::NotApplicable,
        last_touched: None,
        eligible: false,
        reason: Some(reason),
        note: None,
        pre_ticked: false,
        tick_reason: None,
        canonical: String::new(),
        docker: None,
    }
}

/// "a, b, c and 2 more".
fn short_list(labels: &[String]) -> String {
    match labels.len() {
        0..=3 => labels.join(", "),
        n => format!("{} and {} more", labels[..3].join(", "), n - 3),
    }
}

fn candidate(e: &Engine, row: Row, ctx: &ScanCtx) -> Candidate {
    let images = |imgs: Vec<Image>| -> (Vec<String>, Vec<String>, u64) {
        let bytes = imgs.iter().fold(0u64, |s, i| s.saturating_add(i.bytes));
        let labels = imgs.iter().flat_map(|i| i.labels.clone()).collect();
        (imgs.into_iter().map(|i| i.id).collect(), labels, bytes)
    };
    let (id, folder, note, ids, labels, bytes) = match row {
        Row::Container { id, name, image, bytes } => (
            format!("{CONTAINER_PREFIX}{id}"),
            name.clone(),
            format!("Stopped container · image {image}"),
            vec![id],
            vec![name],
            bytes,
        ),
        Row::Dangling(imgs) => {
            let n = imgs.len();
            let (ids, labels, bytes) = images(imgs);
            let what = if n == 1 { "image" } else { "images" };
            (DANGLING_ID.into(), "Dangling images".into(), format!("{n} untagged {what} · removed with docker rmi"), ids, labels, bytes)
        }
        Row::Unused(imgs) => {
            let (ids, labels, bytes) = images(imgs);
            (UNUSED_ID.into(), "Unused tagged images".into(), short_list(&labels), ids, labels, bytes)
        }
        Row::BuildCache { bytes } => {
            (BUILD_CACHE_ID.into(), "Build cache".into(), "Cleaned with docker builder prune".into(), vec![], vec![], bytes)
        }
    };
    let mut c = Candidate {
        id,
        kind: CandidateKind::Docker,
        path: format!("Docker ({}): {folder}", e.context),
        folder,
        project: GROUP.into(),
        size: Some(bytes),
        badge: GitBadge::NotApplicable,
        last_touched: None,
        eligible: true,
        reason: None,
        note: Some(note),
        pre_ticked: false,
        tick_reason: None,
        canonical: String::new(),
        docker: Some(DockerRef { context: e.context.clone(), endpoint: e.endpoint.clone(), ids, labels }),
    };
    defaults::apply_tick(&mut c, ctx.now, ctx.age_days);
    c
}

/// Spec: dangling images and build cache start ticked; unused tagged images
/// and stopped containers never do.
pub fn tick_decision(c: &Candidate) -> Result<(), String> {
    let id = c.id.as_str();
    if id.starts_with(CONTAINER_PREFIX) {
        return Err("A stopped container's files may hold data".into());
    }
    match id {
        DANGLING_ID | BUILD_CACHE_ID if c.size.unwrap_or(0) > 0 => Ok(()),
        DANGLING_ID | BUILD_CACHE_ID => Err("Nothing to free".into()),
        UNUSED_ID => Err("Locally built images may not be pulled again".into()),
        _ => Err("Not a Docker item Sweep knows".into()),
    }
}

impl Source for DockerSource {
    fn kind(&self) -> CandidateKind {
        CandidateKind::Docker
    }

    fn detect(&self, ctx: &ScanCtx, found: &(dyn Fn(Candidate) + Sync)) {
        if ctx.cancel.load(Ordering::Relaxed) {
            return;
        }
        let e = match self.engine() {
            Ok(None) => return,
            Ok(Some(e)) => e,
            Err(reason) => return found(refused(reason)),
        };
        match self.read_rows(&e) {
            Ok(rows) => rows.into_iter().for_each(|row| found(candidate(&e, row, ctx))),
            Err(reason) => found(refused(reason)),
        }
    }

    /// Never called: Docker rows have no folder to measure (Decision 11).
    fn after_measure(&self, _: &mut Candidate, _: &Measured, _: i64, _: u32) -> Option<&'static str> {
        Some("Not a folder")
    }

    /// Path and name exclusions are about folders; Docker rows have none.
    fn excluded_now(&self, _: &Candidate) -> bool {
        false
    }

    fn clean(&self, _c: &Candidate, _dry_run: bool) -> CleanOutcome {
        CleanOutcome::Skipped { reason: "Not yet".into() } // replaced in Task 6
    }
}
```

`defaults.rs`, in `tick_decision` after the cache line:

```rust
    if c.kind == CandidateKind::Docker {
        return crate::sources::docker::tick_decision(c);
    }
```

`sources/mod.rs`, in `standard`, after the cache source: `Box::new(docker::DockerSource::standard()),`, and update the doc comment ("Caches and Docker are checked whatever the roots are"). Remove the `#[ignore]` from `every_kind_has_exactly_one_standard_source`.

Check that no test runs `detect` on `sources::standard` (it would run the real `docker`): `grep -rn "standard(" src --include=*.rs`. Each use in tests must only build sources, or only call `excluded_now`/`clean` on non-Docker rows.

- [ ] **Step 3:** `cargo test -j 2`, clippy (mark per the conventions). Commit `feat(docker): detect Docker's reclaimable data`.

---

### Task 5: The scan pipeline and rows without a folder

**Files:** `src-tauri/src/sweep.rs`.

- [ ] **Step 1: Failing test** (in `sweep.rs`'s `tests`)

```rust
    #[test]
    fn docker_rows_are_neither_walked_nor_folded_into_folders() {
        let (_t, root) = tmp();
        let docker = |id: &str, path: &str, size: u64| Candidate {
            id: id.into(),
            kind: CandidateKind::Docker,
            path: path.into(),
            folder: id.into(),
            project: "Docker".into(),
            size: Some(size),
            badge: GitBadge::NotApplicable,
            last_touched: None,
            eligible: true,
            reason: None,
            note: Some("n".into()),
            pre_ticked: true,
            tick_reason: None,
            canonical: String::new(),
            docker: None,
        };
        // Paths that would nest, or name a real folder, as folders.
        let rows = vec![
            docker("docker:a", "Docker (x): a", 5),
            docker("docker:b", "Docker (x): a\\b", 7),
            docker("docker:c", &root.to_string_lossy(), 9),
        ];
        let input = ScanInput {
            scan_id: "s1".into(),
            now: now_secs(),
            age_days: 30,
            sources: vec![Box::new(FakeSource::new(CandidateKind::Docker, rows))],
        };
        let sink = VecSink::default();
        let r = run_scan(&input, &AtomicBool::new(false), &sink);
        let mut got: Vec<(String, Option<u64>, bool)> =
            r.candidates.iter().map(|c| (c.id.clone(), c.size, c.eligible)).collect();
        got.sort();
        assert_eq!(
            got,
            [("docker:a".into(), Some(5), true), ("docker:b".into(), Some(7), true), ("docker:c".into(), Some(9), true)],
            "sizes are Docker's, nothing dropped or refused"
        );
        let mut sized = sink.sized.lock().unwrap().clone();
        sized.sort();
        assert_eq!(sized, [("docker:a".into(), 5), ("docker:b".into(), 7), ("docker:c".into(), 9)]);
    }
```

Run it. Expected: FAIL (`docker:b` dropped as nested in `docker:a`, and/or sizes replaced by a walk).

- [ ] **Step 2: Implement** (in `run_scan`)

Replace `drop_nested(&mut cands, input.now, input.age_days);` and the sizing loop:

```rust
    // Rows without a folder (Docker) arrive sized from their own tool's
    // figures: never walked, never folded into folders (Decision 11).
    let (mut folders, others): (Vec<Candidate>, Vec<Candidate>) =
        first.into_inner().unwrap().kept.into_iter().partition(|c| c.kind.has_folder());
    drop_nested(&mut folders, input.now, input.age_days);

    let seen = Seen::default();
    for projects in [true, false] {
        folders
            .par_iter_mut()
            .filter(|c| (c.kind == CandidateKind::ProjectFolder) == projects)
            .for_each(|c| size_one(c, input, &seen, cancel, sink));
    }
    for c in &others {
        if let Some(size) = c.size {
            sink.sized(&c.id, size, c.note.as_deref());
        }
    }
    let mut cands = folders;
    cands.extend(others);
    cands.sort_by_key(|c| std::cmp::Reverse(c.size));
```

(Remove the old `let mut cands = first.into_inner()…kept;` line.)

- [ ] **Step 3:** `cargo test -j 2`, clippy. Commit `feat(scan): rows without a folder are sized by their source`.

---

### Task 6: Cleaning Docker items

**Files:** `src-tauri/src/sources/docker.rs`, `src-tauri/src/sources/mod.rs`, `src-tauri/src/clean.rs`.

- [ ] **Step 1: Failing tests** (append to `docker.rs`'s `tests`)

```rust
    /// The recorded engine, with `system df` totals going down by `freed`
    /// after the first read, and every removal answered by `remove`.
    fn engine_freeing(
        freed: u64,
        remove: impl Fn(&[String]) -> Result<Output, ProcError> + Send + Sync + 'static,
    ) -> (DockerSource, Calls) {
        let totals = Mutex::new(0usize);
        source(move |args| match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            [_, "system", "df", "-v", "--format", "json"] => ok(DF_V),
            [_, "system", "df", "--format", "json"] => {
                let mut n = totals.lock().unwrap();
                *n += 1;
                let bytes = if *n == 1 { 10_000_000_000 } else { 10_000_000_000 - freed };
                ok(format!("{{\"Type\":\"Images\",\"Size\":\"{bytes}B\"}}\n").as_bytes())
            }
            _ => remove(args),
        })
    }

    fn scanned(id: &str) -> Candidate {
        let (src, _) = source(recorded);
        detect(&src).into_iter().find(|c| c.id == id || c.folder == id).unwrap_or_else(|| panic!("{id}"))
    }

    fn removals(calls: &Calls) -> Vec<Vec<String>> {
        calls
            .lock()
            .unwrap()
            .iter()
            .map(|(a, _, _)| a.clone())
            .filter(|a| !(a[0] == "context" || a.get(1).is_some_and(|s| s == "system")))
            .collect()
    }

    const MYSQL: &str = "21754f358af27f1a4e15ede2a728ce398fac4ffd3800cecf5e1743853e38db15";

    #[test]
    fn a_stopped_container_is_removed_by_its_id_pinned_to_the_context() {
        let c = scanned("demo-mysql");
        let (src, calls) = engine_freeing(32_800, |_| ok(b""));
        assert_eq!(src.clean(&c, false), CleanOutcome::Freed { bytes: 32_800 });
        assert_eq!(removals(&calls), [vec!["--context=desktop-linux".to_string(), "rm".into(), "--".into(), MYSQL.into()]]);
    }

    #[test]
    fn images_are_removed_one_by_one_by_the_exact_ids_shown() {
        let c = scanned(UNUSED_ID);
        let (src, calls) = engine_freeing(333_300, |_| ok(b""));
        assert_eq!(src.clean(&c, false), CleanOutcome::Freed { bytes: 333_300 });
        assert_eq!(removals(&calls), [vec!["--context=desktop-linux".to_string(), "rmi".into(), "--".into(), IMG.into()]]);
    }

    #[test]
    fn the_build_cache_is_pruned_without_all() {
        let c = scanned(BUILD_CACHE_ID);
        let (src, calls) = engine_freeing(53_560, |_| ok(b""));
        assert_eq!(src.clean(&c, false), CleanOutcome::Freed { bytes: 53_560 });
        assert_eq!(removals(&calls), [vec!["--context=desktop-linux".to_string(), "builder".into(), "prune".into(), "-f".into()]]);
    }

    #[test]
    fn no_removal_ever_widens() {
        // Every argument list any Docker clean can produce.
        for id in [UNUSED_ID, BUILD_CACHE_ID, "demo-mysql", "web-auth-e2e-1"] {
            let c = scanned(id);
            let (src, calls) = engine_freeing(1, |_| ok(b""));
            src.clean(&c, false);
            for a in removals(&calls) {
                for banned in ["-a", "--all", "--force", "-v", "--volumes", "prune -a", "image", "system", "volume", "container"] {
                    assert!(!a.iter().any(|x| x == banned), "{id}: {a:?}");
                }
                assert!(a[0].starts_with("--context="), "{a:?}");
            }
        }
    }

    #[test]
    fn only_what_is_still_there_as_shown_is_removed() {
        let mut c = scanned(UNUSED_ID);
        // The scan showed a second image that has since gone (or gained a
        // container): it is left alone, never looked up by name.
        let gone = format!("sha256:{}", hex(9));
        c.docker.as_mut().unwrap().ids.push(gone.clone());
        let (src, calls) = engine_freeing(333_300, |_| ok(b""));
        src.clean(&c, false);
        let r = removals(&calls);
        assert_eq!(r.len(), 1);
        assert!(!r[0].contains(&gone));
    }

    #[test]
    fn nothing_left_or_a_changed_context_skips_without_removing() {
        let mut c = scanned("demo-mysql");
        c.docker.as_mut().unwrap().ids = vec![hex(9)];
        c.id = format!("{CONTAINER_PREFIX}{}", hex(9));
        let (src, calls) = engine_freeing(0, |_| ok(b""));
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());

        let mut c = scanned(UNUSED_ID);
        c.docker.as_mut().unwrap().context = "other".into();
        let (src, calls) = engine_freeing(0, |_| ok(b""));
        assert_eq!(src.clean(&c, false), CleanOutcome::Skipped { reason: "Docker context changed since the scan".into() });
        assert!(removals(&calls).is_empty());

        let mut c = scanned(UNUSED_ID);
        c.docker.as_mut().unwrap().endpoint = "npipe:////./pipe/other".into();
        let (src, calls) = engine_freeing(0, |_| ok(b""));
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn a_container_running_again_is_skipped() {
        let c = scanned("demo-mysql");
        let running = String::from_utf8_lossy(DF_V).replacen("\"exited\"", "\"running\"", 1).into_bytes();
        let (src, calls) = source(move |args| match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            [_, "system", "df", "-v", "--format", "json"] => ok(&running),
            _ => ok(b"{\"Size\":\"1GB\"}"),
        });
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn a_dry_run_reads_and_removes_nothing() {
        let c = scanned(UNUSED_ID);
        let (src, calls) = engine_freeing(0, |_| panic!("nothing runs"));
        assert_eq!(src.clean(&c, true), CleanOutcome::DryRun { bytes: 333_300, note: None });
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn failures_are_reported_per_id() {
        let mut c = scanned(UNUSED_ID);
        // Two shown, both still there: pretend the recorded `node` image is listed twice
        // by giving the row a second real unused id from a custom df.
        let two = df(
            &[image(IMG, "node", "24-alpine", "0", "333.3kB"), image(&format!("sha256:{}", hex(2)), "app", "1", "0", "1MB")].join(","),
            "",
            "",
        );
        c.docker.as_mut().unwrap().ids = vec![IMG.into(), format!("sha256:{}", hex(2))];
        let call = Mutex::new(0usize);
        let (src, _) = source(move |args| match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            [_, "system", "df", "-v", "--format", "json"] => ok(&two),
            [_, "system", "df", "--format", "json"] => {
                let mut n = call.lock().unwrap();
                *n += 1;
                ok(if *n == 1 { b"{\"Size\":\"2MB\"}" } else { b"{\"Size\":\"1MB\"}" })
            }
            [_, "rmi", "--", id] if id.ends_with(&hex(2)[..8]) => fail("Error response from daemon: conflict: image is referenced in multiple repositories"),
            _ => ok(b""),
        });
        assert_eq!(
            src.clean(&c, false),
            CleanOutcome::Partial {
                freed: 1_000_000,
                reason: "docker rmi failed (exit code 1): Error response from daemon: conflict: image is referenced in multiple repositories".into(),
            }
        );

        let (src, _) = engine_freeing(0, |_| fail("Error response from daemon: busy"));
        assert_eq!(
            src.clean(&scanned("demo-mysql"), false),
            CleanOutcome::Failed { reason: "docker rm failed (exit code 1): Error response from daemon: busy".into() }
        );
    }

    #[test]
    fn unreadable_totals_before_means_nothing_runs() {
        let c = scanned("demo-mysql");
        let (src, calls) = source(|args| match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            [_, "system", "df", "-v", "--format", "json"] => ok(DF_V),
            [_, "system", "df", "--format", "json"] => fail("boom"),
            _ => ok(b""),
        });
        assert_eq!(src.clean(&c, false), CleanOutcome::Skipped { reason: "Docker can't be read right now".into() });
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn a_refused_or_foreign_row_is_never_cleaned() {
        let (src, calls) = source(recorded);
        let mut c = scanned("demo-mysql");
        c.eligible = false;
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        let mut c = scanned("demo-mysql");
        c.docker = None;
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn containers_go_before_images_and_the_build_cache_last() {
        assert!(clean_rank(&format!("{CONTAINER_PREFIX}x")) < clean_rank(DANGLING_ID));
        assert_eq!(clean_rank(DANGLING_ID), clean_rank(UNUSED_ID));
        assert!(clean_rank(UNUSED_ID) < clean_rank(BUILD_CACHE_ID));
        assert!(clean_rank(ENGINE_ID) > clean_rank(BUILD_CACHE_ID));
    }
```

In `clean.rs`'s tests:

```rust
    #[test]
    fn one_at_a_time_items_run_caches_then_docker_containers_then_images() {
        use crate::sources::docker::{BUILD_CACHE_ID, CONTAINER_PREFIX, DANGLING_ID, UNUSED_ID};
        let item = |id: &str, kind: CandidateKind| Candidate {
            id: id.into(),
            kind,
            eligible: true,
            ..crate::sources::fake::FakeSource::new(kind, vec![]).sample()
        };
        let container = format!("{CONTAINER_PREFIX}abc");
        let cands = vec![
            item(BUILD_CACHE_ID, CandidateKind::Docker),
            item(UNUSED_ID, CandidateKind::Docker),
            item("cache:npm", CandidateKind::Cache),
            item(&container, CandidateKind::Docker),
            item(DANGLING_ID, CandidateKind::Docker),
        ];
        let order = Mutex::new(Vec::new());
        let srcs = |_: &Arc<GitCache>| -> Result<Sources, String> {
            Ok(vec![
                Box::new(FakeSource::new(CandidateKind::Docker, vec![])),
                Box::new(FakeSource::new(CandidateKind::Cache, vec![])),
            ])
        };
        run_clean(&cands, &srcs, &AtomicBool::new(false), false, &|r| order.lock().unwrap().push(r.id.clone()));
        assert_eq!(
            order.into_inner().unwrap(),
            ["cache:npm", container.as_str(), UNUSED_ID, DANGLING_ID, BUILD_CACHE_ID],
            "stable within a rank"
        );
    }
```

If `FakeSource` has no `sample()` helper, add one to `sources/mod.rs`'s `fake` module: a `pub fn sample(&self) -> Candidate` returning an eligible, unticked candidate of `self.kind` with empty strings and `docker: None`. Or build the literal inline in the test.

Run them. Expected: FAIL (`clean` returns "Not yet", no `clean_rank`).

- [ ] **Step 2: Implement** (in `docker.rs`)

```rust
use crate::proc::{exit_text, last_line, TOOL_TIMEOUT};

/// Where a Docker item goes among the one-at-a-time items (Decision 8):
/// containers, then images, then the build cache.
pub fn clean_rank(id: &str) -> u8 {
    if id.starts_with(CONTAINER_PREFIX) {
        return 1;
    }
    match id {
        DANGLING_ID | UNUSED_ID => 2,
        BUILD_CACHE_ID => 3,
        _ => 4,
    }
}

/// Of what the dialog showed, what is still there now in the same category
/// (Decision 7): the ids to remove and what they free.
fn still_there(c: &Candidate, shown: &DockerRef, rows: &[Row]) -> Option<(Vec<String>, u64)> {
    let ours = |id: &String| shown.ids.contains(id);
    let pick = |imgs: &Vec<Image>| {
        let keep: Vec<&Image> = imgs.iter().filter(|i| ours(&i.id)).collect();
        let bytes = keep.iter().fold(0u64, |s, i| s.saturating_add(i.bytes));
        (!keep.is_empty()).then(|| (keep.into_iter().map(|i| i.id.clone()).collect(), bytes))
    };
    rows.iter().find_map(|row| match (c.id.as_str(), row) {
        (DANGLING_ID, Row::Dangling(imgs)) | (UNUSED_ID, Row::Unused(imgs)) => pick(imgs),
        (BUILD_CACHE_ID, Row::BuildCache { bytes }) => Some((vec![], *bytes)),
        (id, Row::Container { id: now, bytes, .. })
            if id.strip_prefix(CONTAINER_PREFIX) == Some(now.as_str()) && ours(now) =>
        {
            Some((vec![now.clone()], *bytes))
        }
        _ => None,
    })
}

impl DockerSource {
    /// Docker's whole total now (`system df`), for "freed" (Decision 9).
    fn total_now(&self, e: &Engine) -> Option<u64> {
        match self.docker(e, &["system", "df", "--format", "json"], DETECT_TIMEOUT) {
            Ok(o) if o.code == Some(0) => total(&o.stdout),
            _ => None,
        }
    }

    fn clean_docker(&self, c: &Candidate, dry_run: bool) -> CleanOutcome {
        let skipped = |r: &str| CleanOutcome::Skipped { reason: r.to_string() };
        if !c.eligible {
            return skipped("Not eligible");
        }
        let Some(shown) = &c.docker else { return skipped("Not a Docker item Sweep knows") };
        let e = match self.engine() {
            Ok(Some(e)) => e,
            Ok(None) => return skipped("docker is not installed"),
            Err(reason) => return CleanOutcome::Skipped { reason },
        };
        if e.context != shown.context || e.endpoint != shown.endpoint {
            return skipped("Docker context changed since the scan");
        }
        let rows = match self.read_rows(&e) {
            Ok(rows) => rows,
            Err(reason) => return CleanOutcome::Skipped { reason },
        };
        let Some((ids, bytes)) = still_there(c, shown, &rows) else {
            return skipped("No longer there to remove (in use, running or gone)");
        };
        if dry_run {
            return CleanOutcome::DryRun { bytes, note: None };
        }
        let Some(before) = self.total_now(&e) else {
            return skipped("Docker can't be read right now");
        };
        // One command per id, so each failure is reported (Decision 8). Ids
        // are checked hex (never a flag); `--` ends the options anyway.
        let commands: Vec<Vec<&str>> = if c.id == BUILD_CACHE_ID {
            vec![vec!["builder", "prune", "-f"]]
        } else {
            let verb = if c.id.starts_with(CONTAINER_PREFIX) { "rm" } else { "rmi" };
            ids.iter().map(|id| vec![verb, "--", id.as_str()]).collect()
        };
        let mut failures = Vec::new();
        for cmd in &commands {
            match self.docker(&e, cmd, TOOL_TIMEOUT) {
                Ok(o) if o.code == Some(0) => {}
                Ok(o) => failures.push(format!("docker {} failed ({}): {}", cmd[0], exit_text(o.code), last_line(&o.stderr))),
                Err(err) => failures.push(format!("docker {} {err}", cmd[0])),
            }
        }
        let freed = self.total_now(&e).map_or(0, |after| before.saturating_sub(after));
        let Some(first) = failures.first() else { return CleanOutcome::Freed { bytes: freed } };
        let reason = match failures.len() {
            1 => first.clone(),
            n => format!("{first}, and {} more", n - 1),
        };
        if failures.len() == commands.len() && freed == 0 {
            CleanOutcome::Failed { reason }
        } else {
            CleanOutcome::Partial { freed, reason }
        }
    }
}
```

`Source::clean` becomes `self.clean_docker(c, dry_run)`.

`sources/mod.rs`:

```rust
/// Order of the one-at-a-time items (stable): caches as given, then Docker:
/// stopped containers, images, the build cache (spec: containers first).
pub fn clean_rank(c: &Candidate) -> u8 {
    match c.kind {
        CandidateKind::Docker => docker::clean_rank(&c.id),
        _ => 0,
    }
}
```

`clean.rs`, in `run_clean`, after the partition:

```rust
    let mut seq = seq;
    // Caches as given, then Docker containers, images, the build cache.
    seq.sort_by_key(|c| sources::clean_rank(c));
```

Update `run_clean`'s doc comment: "then the rest one at a time, caches in the caller's order, then Docker (containers, images, build cache)".

- [ ] **Step 3: Remove every dead-code mark** (`grep -rn "step 4: used from" src` prints nothing; clippy passes; if clippy names an item as unused now, delete it).

- [ ] **Step 4:** `cargo test -j 2`, clippy. Commit `feat(docker): clean Docker items by the exact ids shown`.

---

### Task 7: Frontend

**Files:** `src/api.ts`, `src/clean/testData.ts`, `src/clean/grouping.ts`, `src/clean/grouping.test.ts`, `src/clean/CandidateList.tsx`, `src/clean/CandidateList.test.tsx`, `src/clean/ConfirmDialog.tsx`, `src/clean/ConfirmDialog.test.tsx`, `src/clean/CleanView.tsx`, `src/clean/CleanView.test.tsx`.

- [ ] **Step 1: Types and test data**

`api.ts`:

```ts
export type CandidateKind = "projectFolder" | "cache" | "docker";

/** A Docker row's engine and exactly what the confirm dialog lists. */
export interface DockerRef {
  context: string;
  endpoint: string;
  ids: string[];
  /** Image tags, or a container's name. */
  labels: string[];
}
```

and in `Candidate`: `/** Docker rows only. */ docker?: DockerRef | null;`.

`testData.ts`:

```ts
export function dockerCand(over: Partial<Candidate> & { id: string }): Candidate {
  return cand({
    kind: "docker",
    path: `Docker (desktop-linux): ${over.folder ?? "Build cache"}`,
    folder: "Build cache",
    project: "Docker",
    badge: "notApplicable",
    lastTouched: null,
    canonical: "",
    docker: { context: "desktop-linux", endpoint: "npipe:////./pipe/x", ids: [], labels: [] },
    ...over,
  });
}
```

- [ ] **Step 2: Failing tests**

`grouping.test.ts`:

```ts
test("Docker rows form one group in the kind view", () => {
  const g = groupCandidates(
    [dockerCand({ id: "docker:build-cache", size: 5 }), dockerCand({ id: "docker:unused-images", folder: "Unused tagged images", size: 7 })],
    "kind",
  );
  expect(g.map((x) => [x.key, x.label, x.total])).toEqual([[DOCKER_KEY, DOCKER_GROUP, 12]]);
});
```

`CandidateList.test.tsx` (follow the file's existing render helper):

```tsx
test("a Docker row is named by its label in both views", () => {
  // render the list with dockerCand({ id: "docker:container:abc", folder: "demo-mysql", note: "Stopped container · image mysql:8.0" })
  // in "kind" view, then assert screen.getByRole("checkbox", { name: "demo-mysql" }) exists.
});
```

Write it with the same helper the file's other tests use; the assertion is the checkbox named `demo-mysql` in the `kind` view.

`ConfirmDialog.test.tsx`:

```tsx
test("Docker items are listed with their tags and how they go", () => {
  render(
    <ConfirmDialog
      items={[
        dockerCand({ id: "docker:container:abc", folder: "demo-mysql", size: 1000 }),
        dockerCand({
          id: "docker:unused-images",
          folder: "Unused tagged images",
          size: 2000,
          docker: { context: "desktop-linux", endpoint: "npipe:////./pipe/x", ids: ["sha256:1", "sha256:2"], labels: ["node:24-alpine", "app:v1"] },
        }),
      ]}
      dryRun={false}
      onConfirm={vi.fn()}
      onCancel={vi.fn()}
    />,
  );
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toContain("demo-mysql");
  expect(screen.getByText("node:24-alpine")).toBeTruthy();
  expect(screen.getByText("app:v1")).toBeTruthy();
  expect(dialog.getAttribute("aria-describedby")!.split(" ").length).toBe(2);
  expect(dialog.textContent).toContain("stopped containers first, then images by the exact ids listed");
  expect(dialog.textContent).toContain("shrinks only after it is compacted");
});

test("a dry run doesn't explain how Docker items go", () => {
  render(<ConfirmDialog items={[dockerCand({ id: "docker:build-cache" })]} dryRun onConfirm={vi.fn()} onCancel={vi.fn()} />);
  expect(screen.getByRole("dialog").textContent).not.toContain("compacted");
});
```

`CleanView.test.tsx`:

```tsx
test("a Docker row offers no right-click menu (no folder to reveal or exclude)", async () => {
  fakeScan([dockerCand({ id: "docker:build-cache", size: 1000 })], []);
  render(<CleanView />);
  const box = await screen.findByRole("checkbox", { name: "Build cache" });
  fireEvent.contextMenu(box.parentElement!);
  expect(screen.queryByRole("menu")).toBeNull();
});
```

Run `npm test`. Expected: the new tests fail.

- [ ] **Step 3: Implement**

`grouping.ts`:

```ts
export const DOCKER_GROUP = "Docker";
/** The Docker group's key in the kind view. */
export const DOCKER_KEY = ":docker";
```

and in `groupOf`, after the cache line: `if (c.kind === "docker") return { key: DOCKER_KEY, label: DOCKER_GROUP };`. Update the doc comment ("Caches and Docker each form one group in both views").

`CandidateList.tsx`, in `ItemRow`: `const named = c.kind !== "projectFolder" || props.groupBy === "project";` and the comment ("A cache or Docker row is named by its label").

`CleanView.tsx`:
- `onContextMenu={(c, x, y) => c.kind !== "docker" && setMenu({ c, x, y })}` with the comment `// Docker rows have no folder to reveal or exclude.`
- `itemLabel`: `return item ? (item.kind === "projectFolder" ? item.path : item.folder) : id;`

`ConfirmDialog.tsx`:

```tsx
import { CACHE_KEY, DOCKER_KEY, groupCandidates, noun } from "./grouping";
// …
  const dockerId = useId();
  const docker = items.filter((c) => c.kind === "docker").sort((a, b) => (b.size ?? -1) - (a.size ?? -1));
  const hasDocker = !dryRun && docker.length > 0;
  const described = [mainId, hasTool && toolId, hasByHand && handId, hasPnpm && pnpmId, hasDocker && dockerId]
    .filter(Boolean)
    .join(" ");
```

After the pnpm paragraph:

```tsx
        {hasDocker && (
          <p id={dockerId}>
            Docker items are removed with docker itself, one at a time: stopped containers first, then images by the
            exact ids listed here, then the build cache. Docker Desktop's disk file shrinks only after it is compacted.
          </p>
        )}
```

In the kinds list, after the `CACHE_KEY` block:

```tsx
              {g.key === DOCKER_KEY && (
                <ul>
                  {docker.map((c) => (
                    <li key={c.id}>
                      {`${c.folder} · ${c.size == null ? "not yet measured" : humanSize(c.size)}`}
                      {c.id === "docker:unused-images" && c.docker && c.docker.labels.length > 0 && (
                        <ul>
                          {c.docker.labels.map((l) => (
                            <li key={l}>{l}</li>
                          ))}
                        </ul>
                      )}
                    </li>
                  ))}
                </ul>
              )}
```

- [ ] **Step 4:** `npm test`, `npm run build`. Commit `feat(ui): Docker rows, group and confirm-dialog details`.

---

### Task 8: README

- [ ] **Step 1:** After the "Global caches" section, add:

```markdown
## Docker

When Docker Desktop is running, the Clean tab also lists what Docker can give
back, read with Docker's own `docker system df`:

- **Dangling images** (no tag, no container) and the **build cache** (what
  `docker builder prune` frees) start ticked.
- **Unused tagged images** (one row; the confirm dialog lists the tags) and each
  **stopped container** never start ticked: a locally built image may not be
  pulled again, and a container's files may hold data.

Sweep removes them with `docker` itself, one at a time: stopped containers
first, then images by the exact ids the dialog listed, then the build cache. It
never touches volumes, and it only works with a Docker engine on this machine
(a remote context is skipped). Docker Desktop's disk file only shrinks after
it is compacted.
```

- [ ] **Step 2:** Commit `docs: README covers Docker`.

---

### Task 9: Verification and review

- [ ] **Step 1: Full checks.** `cargo test -j 2`, clippy, `npm test`, `npm run build`, `npx tauri build --debug --no-bundle` (with `CARGO_BUILD_JOBS=2`). All pass.

- [ ] **Step 2: Docker Desktop stopped.** With Docker Desktop not running, trigger a scan without a window:
  1. Back up `%APPDATA%\Sweep\schedule.json`.
  2. Set its `lastScanAt` two days back.
  3. Start `sweep.exe --background` and wait for `lastScanAt` to move.
  4. Expected: `last-scan.json` has exactly one Docker row, `docker:engine`, not eligible, reason "Docker not running", size 0.

- [ ] **Step 3: Docker Desktop running** (`docker desktop start`). Repeat Step 2's scan. Expected:
  - The Docker rows match `docker system df -v` row for row: names, sizes as Docker writes them, build cache = the non-shared, unused part.
  - The build cache is pre-ticked (if > 0), the unused images and stopped containers are not.
  - While the scan runs, poll `Win32_Process` for `docker.exe` children of `sweep.exe`: `Priority` 6 (daily scan).

- [ ] **Step 4: Clean, by hand in the window (owner, GUI).** Make throwaway items, then Reclaim them from the window:
  1. `docker create --name sweep-test busybox` (a stopped container).
  2. `docker pull hello-world` (an unused tagged image).
  3. A dangling image: `docker build -t sweep-dangle -` from `FROM busybox\nRUN echo 1`, then again with `echo 2`.
  4. Rescan. Tick the `sweep-test` container, the unused-images row (check the dialog lists `hello-world:latest` and whatever else is unused) and the dangling row. Reclaim.
  5. Expected: the container goes first, then the images. Each reports freed bytes, and `history.jsonl` has a line per item. `docker ps -a` / `docker images` no longer show them. Nothing else changed: compare `docker images -a`, `docker ps -a` and `docker volume ls` before and after.
  6. Dry run: with Dry run on, Reclaim the same kind of rows. Nothing is removed and the summary says "Dry run".

  Afterwards, stop Docker Desktop (`docker desktop stop`) and restore `schedule.json`.

- [ ] **Step 5: Opus review of the finished work** (owner rule). Dispatch an Opus subagent (`model: opus`), read-only, on `git diff f9f55ef..HEAD` against this plan and the spec. Ask:
  - Can any command remove more than the dialog listed, touch a volume, or reach a remote engine?
  - Can scanned content or the environment steer docker (flags, context, config)?
  - Do refused, gone, running or re-tagged items ever get removed?
  - Is any step 1–3 safety test weakened?
  - Do the scan pipeline changes (rows without a folder) break folder de-duplication for projects and caches?
  - Will CI pass?

  Fold its findings in, then re-run Step 1.

- [ ] **Step 6: Report** what was observed, including anything that differs from the expectations above, and the review's findings and how they were handled.

---

## Self-review (done while writing)

- **Spec coverage:**

  | Spec item | Where |
  |---|---|
  | Local endpoint only; remote context → grey row | Decision 1, Task 3 (`local_context`), Task 4 |
  | Daemon not reachable → "Docker not running" | Decision 4, Task 4 |
  | Rows from `docker system df -v --format json` | Task 3 (`rows`), Task 4 |
  | Dangling images / build cache pre-ticked | Decision 5, Task 4 (`tick_decision`) |
  | Unused tagged images: one row, dialog lists tags, never pre-ticked | Decisions 5, 12, Tasks 4, 7 |
  | Each stopped container, never pre-ticked | Decision 5, Task 4 |
  | Sequential, containers first, then images | Decision 8, Task 6 (`clean_rank`) |
  | Images by exact ids shown, never `prune -a` | Decisions 6, 7, Task 6 |
  | Freed = change in Docker's `df` totals; VHDX note | Decision 9, Task 6, Task 7 (dialog) |
  | Volumes never | Decision 6, Task 6 (`no_removal_ever_widens`) |
  | Detection 60 s, clean 15 min, no console window | Decision 2, Task 4, Task 6 |
  | Test: parse recorded JSON; never pre-ticked; exact ids; remote skipped | Tasks 3, 4, 6 |

- **Placeholders:** the `CandidateList` test in Task 7 names its assertion and says to reuse the file's render helper; everything else has its code.
- **Names used across tasks:**
  - `model`: `CandidateKind::Docker`, `has_folder`, `DockerRef { context, endpoint, ids, labels }`, `Candidate.docker`.
  - `proc`: `exit_text`, `last_line`.
  - `docker`: `parse_size`, `local_context`, `rows`, `total`, `Row`, `Image`, `UNREADABLE`, `DockerSource::{new, standard}`, `tick_decision`, `clean_rank`, `GROUP`, `ENGINE_ID`, `DANGLING_ID`, `UNUSED_ID`, `BUILD_CACHE_ID`, `CONTAINER_PREFIX`, `DETECT_TIMEOUT`.
  - `sources`: `clean_rank`.
  - Frontend: `DockerRef`, `dockerCand`, `DOCKER_GROUP`, `DOCKER_KEY`.

## Opus review (2026-11-25, against `b63c9ec`) and how it was folded in

The reviewer checked the snippets against the code and the fixtures. Every fixture figure holds: 7 rows, container order, build cache 53_560, total 7_581_170_000, and `round()` absorbs float error. The serde names are right, `--` is accepted by `docker rm`/`rmi`, and the pipeline split keeps `FirstSeen`/`drop_nested` intact. Findings, and what the build does instead of the snippets above:

- **High: `docker builder prune` may go to buildx's selected builder** (a docker-container or cloud builder), not the pinned engine whose cache was measured. Removing `DOCKER_*` also removes `DOCKER_BUILDKIT`. Fixed: inherited `BUILDX_*` are removed too, and the prune runs with `DOCKER_BUILDKIT=0` set after the removal. That is the CLI's own `builder prune`, i.e. the engine's prune API. A test pins the variable, and Task 9 checks the behaviour live.
- **High: re-tagged images would pass the re-check.** `docker rmi <id>` removes every tag in one repository without `--force`, so a tag added after the scan would go unseen. Fixed: `DockerRef` keeps the shown items per image (`items: [{ id, labels }]`, replacing the flat `ids`/`labels`), and `still_there` keeps an unused image only if its current tags equal the shown ones.
- **Medium: `[]` parsed as an empty `Df`.** Fixed: no `#[serde(default)]` on `Df`'s fields.
- **Medium: one unreadable size anywhere refused the whole source.** Fixed: only sizes of entries Sweep would offer are parsed (unused images after grouping, unshared idle build cache, stopped containers).
- **Medium: dangling images weren't shown by id.** Fixed: their items' labels are the 12-hex short ids, which the dialog lists.
- **Medium: a scan waits on Docker and cancel can't interrupt it.** Cancel is now checked between the two commands. Running Docker alongside sizing is left as a follow-up. The spec's 60 s limit stays.
- **Medium: `npipe:////./pipe/../…` passed the local check.** Fixed: after `npipe:////./pipe/`, only `[A-Za-z0-9_.-]+` with no `..`; tested.
- **Low items, all taken:**
  - A failed `df` says "Docker not running" only for a connection error; otherwise "Docker can't be read: <last line>".
  - Context names need 2+ characters.
  - The dialog says a removed container can't be restored and its volumes stay.
  - `FakeDocker` uses the `Calls` alias.
  - The clean-order test builds its candidates inline (no `FakeSource::sample`).
  - `no_removal_ever_widens` asserts the exact argument lists.
- **Not taken:** writing ids and tags into `history.jsonl`. The line records the row's path label, as for caches; a follow-up if wanted.

## Opus review of the finished work (2026-11-25) and how it was folded in

No critical or high finding. The reviewer traced removal safety, the environment handling, the scan-pipeline split and the frontend, and found no weakened step 1–3 test. Taken:
- **Prune target (verified live):** by default `docker builder prune` *is* `docker buildx prune` (Docker Desktop 29.8.2), and a `builder` alias could route it to buildx even with `DOCKER_BUILDKIT=0`. The prune is now `docker --context=X buildx prune -f --builder=X`. buildx refuses to let any other builder take a context's name ("already exists as context builder", checked live), so this is always the context's own docker-driver builder. `DOCKER_BUILDKIT=0` is gone.
- **Images tagged in several repositories:** `rmi <id>` refuses them without `--force`. They are reported ("… is tagged in several repositories; remove it in Docker") without running anything.
- **`rmi --no-prune`:** untagged parents the dialog never listed are kept.
- **Tests added:** an image untagged since the scan, a dangling image tagged since the scan, a container row whose items name another stopped container, multi-repository tags, and telling a repository from a registry port.
- **Dialog wording:** "exactly the images listed here" (tagged images are listed by tag).

Left as follow-ups (low):
- Stop is honoured between rows, not between the `rmi`s of one row.
- Each Docker row re-reads Docker's state (several calls).
- A Partial result's freed figure is engine-wide, so the stored row shrinks by it.
