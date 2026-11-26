<p align="center"><img src="src-tauri/icons/sweep.svg" width="96" alt="Sweep"></p>

# Sweep

A Windows app that finds everything your dev projects can rebuild (`node_modules`,
`target`, `.next`, `dist`, `build`, `.gradle`, `__pycache__`, `.venv`) and gives
the space back in one click.

It also finds the global caches of npm, pnpm, Yarn, Cargo, Gradle, pip and NuGet
and cleans them with the tool's own command where there is one, plus what
Docker and the Android SDK can give back.

## Install

Download `Sweep_<version>_x64-setup.exe` from the
[latest release](https://github.com/patt-rick/storage-analyzer/releases/latest)
and run it. The installer isn't code-signed, so Windows SmartScreen may say it
"protected your PC": choose **More info**, then **Run anyway**. Sweep needs
Windows 10 or 11 (WebView2 is installed with it if it's missing).

If you installed 1.0.x from the `.msi`, uninstall it first (Settings, Apps):
from 1.1 on Sweep ships only the setup `.exe`, and the two would otherwise
sit side by side.

## Updates

From 1.1, Sweep updates itself (1.0.x installs 1.1 by hand once). It looks for a new version on GitHub once a day (turn this off in
Settings, App) and you can check any time with **Check for updates** there.
When one is found, the sidebar says so, and a notification does once if the
window is closed. Nothing installs until you press **Install**, and never
while a scan or clean is running: Sweep closes, installs the update with a
progress bar and opens again. Updates are signed: Sweep only installs ones
signed with the project's key.

## Pages

Sweep has four pages in its sidebar:

- **Clean**: what can be reclaimed, and the list to clean from (below).
- **Explore**: browse any drive or folder by size.
- **History**: every clean Sweep made, what it freed, and what failed.
- **Settings**: the folders to scan, what never to sweep, Recycle Bin and dry
  run, starting with Windows and the reminder threshold. Changes are kept
  while you visit other pages; a bar at the bottom saves or discards them.

## Clean

Add your project folders in Settings, then review what Sweep found (sizes count
hard links once), tick what you want gone and confirm. Safe,
clearly-rebuildable items are pre-ticked; every other row says why it isn't.
The bar under the total splits the space by kind.

To find something, type part of a project, folder or path in the search box,
pick a kind, or tick **Ticked only** to review what's about to go. Sort by
size, oldest or name, group by project or kind, and fold groups away. Ticked
items a filter or a folded group hides are counted in a line under the search
bar: Reclaim still cleans them, and the confirm dialog lists every one.

## Global caches

Listed on the Clean page under **Global caches**, whatever folders you scan. A
cache is listed only if its folder exists. `%LOCALAPPDATA%` and `%USERPROFILE%`
are the only places looked at; overrides such as `CARGO_HOME` or
`npm_config_cache` are not followed.

| Cache | Folder | How it is cleaned |
|---|---|---|
| npm cache | `%LOCALAPPDATA%\npm-cache` | `npm cache clean --force --cache <folder>` |
| pnpm store | `%LOCALAPPDATA%\pnpm\store` | `pnpm store prune --store-dir <folder>` |
| Yarn cache (Yarn 1) | `%LOCALAPPDATA%\Yarn\Cache` | `yarn --no-default-rc cache clean --cache-folder <folder>` |
| Cargo registry cache | `%USERPROFILE%\.cargo\registry\cache` | Sweep deletes it |
| Cargo registry sources | `%USERPROFILE%\.cargo\registry\src` | Sweep deletes it |
| Cargo git checkouts | `%USERPROFILE%\.cargo\git\checkouts` | Sweep deletes it |
| Gradle caches | `%USERPROFILE%\.gradle\caches` | Sweep deletes it |
| pip cache | `%LOCALAPPDATA%\pip\Cache` | `pip --isolated cache purge --cache-dir <folder>` |
| NuGet packages | `%USERPROFILE%\.nuget\packages` | `dotnet nuget locals global-packages --clear` with `NUGET_PACKAGES=<folder>` |

Only Yarn 1 uses `Yarn\Cache`. If a `yarn` is found, Sweep first asks it for its
version (from the Windows folder, with the same settings as a clean); unless it
says Yarn 1, the row can't be selected and nothing is deleted, by hand or
otherwise. It asks again just before cleaning.

If npm, Yarn, pip or dotnet isn't installed, Sweep deletes the folder itself.
pnpm has no such fallback: the store is listed but can't be selected (pnpm isn't
installed; Sweep never deletes it by hand). When Sweep deletes a cache itself it
first renames the folder aside, so a delete that stops part-way never leaves a
half-deleted cache the tool would trust; the reason names any leftover
`*.sweep-deleting-*` folder for you to remove.

Caches over 1 GB are pre-ticked, except the pnpm store: pruning frees only the
packages no project uses, so its size overstates what a clean frees. The npm
cache's size is its `_cacache` folder, the part `npm cache clean` empties (it
leaves `_npx` and the logs), or the whole folder when npm isn't installed and
Sweep deletes it. Caches are cleaned one at a time, after project folders.

## Docker

When Docker Desktop is running, the Clean page also lists what Docker can give
back, read with Docker's own `docker system df`:

- **Dangling images** (no tag, no container) and the **build cache** (the part
  no image shares, which `docker buildx prune` frees) start ticked.
- **Unused tagged images** (one row; the confirm dialog lists the tags) and each
  **stopped container** never start ticked: a locally built image may not be
  pulled again, and a container's files may hold data.

Sweep removes them with `docker` itself, one at a time: stopped containers
first, then images by the exact ids the dialog listed (an image whose tags
changed since the scan is left alone), then the build cache. It never touches
volumes, and it only works with a Docker engine on this machine (a remote
context is skipped). Docker Desktop's disk file only shrinks after it is
compacted.

## Android

The Clean page also lists Android leftovers, none of them ticked to start with:

- **Emulators (AVDs)**, from `ANDROID_AVD_HOME`, else `%ANDROID_USER_HOME%\avd`,
  else `%USERPROFILE%\.android\avd`. An emulator that is running (or left
  lock files) can't be ticked.
- **System images no emulator uses**, only when Sweep could read every
  emulator's settings; if it can't be sure, none are offered.
- **Old build-tools**: every version but the newest release.

The SDK is `ANDROID_HOME`, else `ANDROID_SDK_ROOT`, else
`%LOCALAPPDATA%\Android\Sdk`. Sweep deletes these folders itself (moved aside
first, so an SDK part is never left half-deleted), and an emulator together
with the `.ini` files that point at it. Android Studio's SDK Manager can
install images and build-tools again.

## Explore

The **Explore** page is the storage analyzer Sweep grew from. Pick a drive (or
choose a folder), Scan, then browse: a folder list you can open folders in, a
treemap (click a folder tile to open it), **Largest files** and **By type**.
Right-click anything to show it in Explorer. **Exclusions** skips Windows
system files (on by default) and any names you list (`*` and `?` allowed).

Explore keeps every file of the scan in memory while the window is open, so a
whole drive takes a while and needs a few hundred MB. Closing the window stops
a running scan and frees all of it; Sweep stays small in the tray.

## History

Every item Sweep cleans is logged as it finishes (`%APPDATA%\Sweep\history.jsonl`),
so even a clean that stopped part way is recorded. The History page groups
the log into cleans, newest first, with what each freed, what went to the
Recycle Bin and what failed (open one to see its items and the reasons).
Dry runs are listed as "would free" and never count as freed. Items still in
the Recycle Bin are counted apart: Sweep can't tell when the bin is emptied.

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

## Delete mode

By default Sweep deletes permanently. In Settings, **Move to the Recycle Bin
instead of deleting permanently** sends everything Sweep deletes itself
(project folders, the Cargo and Gradle caches, a cache folder whose tool is
missing, Android emulators, images and build-tools) to the Recycle Bin, where
it can be restored. Caches and Android folders are first renamed aside
(`…sweep-deleting-…`), so a restore brings them back under that name: rename it
back. An item the Recycle Bin can't take (too big, or a drive without one) is
never deleted permanently instead: it is put back where it was and reported as failed. Caches cleaned by
their own tool (npm, pnpm, Yarn, pip, dotnet) and Docker items can't go to the
Recycle Bin. Space comes back only when the bin is emptied, and when the bin is
full Windows drops its oldest items to make room.

## Safety

A folder is only offered when its project marker sits beside it (`package.json`,
`Cargo.toml`, ...), it isn't a link, it isn't under a protected or tool folder,
and git tracks nothing inside it (and it contains no nested `.git`). Every check
runs again just before deleting. Links inside a deleted folder are removed as
links; their targets are never touched.

Sweep never lets git run a command a repository's own config names (filters,
hooks, fsmonitor, fetches), so it can't always tell whether a repository has
changes. Repositories that use Git LFS (or other filters) usually show **Git
state unknown** ("git unknown"); their folders are still offered when nothing
inside is tracked, but never pre-ticked. So are repositories with submodules,
and repositories whose config points git at a network path or another config
file, which Sweep doesn't read at all (their folders aren't offered).

Caches are only ever looked for at their fixed locations under `%LOCALAPPDATA%`
and `%USERPROFILE%` (never on a network path). Each tool is told exactly which
folder to clean, runs from the Windows folder so no project's config can reach
it, and runs without inherited variables that could change what it does. If the
tool fails, nothing is deleted by hand. The pnpm store is never deleted, only
pruned. Cargo and Gradle caches are skipped while Cargo or a Gradle daemon is
running. A cache tool already running when you press Stop finishes first (at
most 15 minutes).

A cache with a git repository or an unreadable folder inside isn't offered
(Cargo's git checkouts may hold repositories), nor is one a tool cleans that
contains a link. The one exception is the links pnpm 10 keeps to the projects
using its store (`<store>\v10\projects\<entry>`): pnpm reads them to know what
is in use, prune never deletes through them, and Sweep never counts or follows
them. Your path and name exclusions apply to caches too. Every check
runs again just before cleaning.

Deletes are permanent unless Recycle Bin mode is on (see Delete mode). Turn on
**Dry run** in Settings to see what would be deleted without deleting anything;
no cache tool runs either.

Settings are stored in `%APPDATA%\Sweep`.

## Build from source

Needs Node 20.19+ or 22.12+, Rust (stable) and the Tauri prerequisites for Windows.

    npm install
    npm run tauri dev      # run it
    npm run tauri build    # installer in src-tauri/target/release/bundle/nsis/

`tauri build` also signs the update files, so it needs the signing key:
set `TAURI_SIGNING_PRIVATE_KEY` (and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`), or
build without them by setting `"createUpdaterArtifacts": false` in
`src-tauri/tauri.conf.json` for a local build. `tauri dev` needs neither.

Tests: `npm test` and `cd src-tauri && cargo test` (needs `git` on PATH).

## Design

See `docs/superpowers/specs/` (the 1.0 redesign is
`2026-11-26-sweep-redesign-and-1.0-design.md`) and the plans in
`docs/superpowers/plans/`. Changes are listed in `CHANGELOG.md`.

## License

MIT. See [LICENSE](LICENSE).

The wordmark is set in [Outfit](https://github.com/Outfitio/Outfit-Fonts) (SIL Open Font License 1.1); see
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
