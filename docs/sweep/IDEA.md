# Sweep

A Windows tray app that finds everything your dev projects can rebuild and gives the disk space back in one click.

## The problem

Every project leaves gigabytes behind: `node_modules`, Rust `target` folders, package-manager caches, old Docker images, Android emulators. Recast's `target` folder alone is 9.7 GB, and 27 repos in `Desktop\repos` each have their own `node_modules`. It piles up quietly until the drive is full.

Existing tools only cover part of it:
- **npkill** only handles `node_modules`.
- **kondo** cleans project folders but not global caches, Docker or emulators.
- Both are terminal tools, with nothing for someone who'd rather click.

## What it does

- **Scan** every drive (or chosen folders) for rebuildable junk:
  - project folders: `node_modules`, `target`, `build`, `dist`, `.next`, `.gradle`, `__pycache__`, `.venv`
  - global caches: npm, pnpm, yarn, Cargo registry, Gradle, pip, NuGet
  - Docker images and build cache, Android emulators and SDK leftovers
- **Show before deleting:** sizes grouped by project and by kind, when each project was last touched, and a git status (so nothing with uncommitted work is touched).
- **One click to reclaim**, with sensible defaults. For example, folders untouched for 30+ days are ticked first.
- **Safe by design:** it only deletes things that can be rebuilt, never source files. Deleted items go to the Recycle Bin, or are removed for good if you choose.
- **Tray reminder** when reclaimable space passes a threshold you set (for example 20 GB).

## Why it fits

- It's my own pain, already sitting on my disk.
- Same stack as Recast and Terminal Workspace (Rust, Tauri 2, React), so the tray, installer and release pipeline can be reused from Recast.
- It finishes `patt-rick/storage-analyzer`, untouched since June 2026.
- It's a quick build, a few days rather than a month.
- It continues the homepage story: *"All that building filled my disk with gigabytes of junk, so I built Sweep."*

## Open questions

- Start from `storage-analyzer` or a fresh repo?
- Windows only at first, or macOS too?
- Name: Sweep is a placeholder.

## Later

A local CI step-debugger: run a GitHub Actions workflow on your machine and pause at any step to fix it. It's harder, but it's the idea most likely to earn money.
