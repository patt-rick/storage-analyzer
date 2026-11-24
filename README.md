# Sweep

A Windows app that finds everything your dev projects can rebuild (`node_modules`,
`target`, `.next`, `dist`, `build`, `.gradle`, `__pycache__`, `.venv`) and gives
the space back in one click.

It also finds the global caches of npm, pnpm, Yarn, Cargo, Gradle, pip and NuGet
and cleans them with the tool's own command where there is one.

## Clean tab

Scan your project folders, review the candidates (sizes count hard links once),
tick what you want gone and confirm. Safe, clearly-rebuildable items are
pre-ticked; every other row says why it isn't.

## Global caches

Listed in the Clean tab under **Global caches**, whatever folders you scan. A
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

Deletes are permanent (not sent to the Recycle Bin). Turn on **Dry run** in
Settings to see what would be deleted without deleting anything; no cache tool
runs either.

Settings are stored in `%APPDATA%\Sweep`.

## Develop

    npm install
    npm run tauri dev

Tests: `npm test` and `cd src-tauri && cargo test` (needs `git` on PATH).

## Design

See `docs/superpowers/specs/2026-11-24-sweep-design.md` and the plans in
`docs/superpowers/plans/`.
