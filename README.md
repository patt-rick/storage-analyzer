# Sweep

A Windows app that finds everything your dev projects can rebuild (`node_modules`,
`target`, `.next`, `dist`, `build`, `.gradle`, `__pycache__`, `.venv`) and gives
the space back in one click.

## Clean tab

Scan your project folders, review the candidates (sizes count hard links once),
tick what you want gone and confirm. Safe, clearly-rebuildable items are
pre-ticked; every other row says why it isn't.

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

Deletes are permanent (not sent to the Recycle Bin). Turn on **Dry run** in
Settings to see what would be deleted without deleting anything.

Settings are stored in `%APPDATA%\Sweep`.

## Develop

    npm install
    npm run tauri dev

Tests: `npm test` and `cd src-tauri && cargo test` (needs `git` on PATH).

## Design

See `docs/superpowers/specs/2026-11-24-sweep-design.md` and the plans in
`docs/superpowers/plans/`.
