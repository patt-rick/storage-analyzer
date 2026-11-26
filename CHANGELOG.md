# Changelog

## 1.1.0 — 2026-11-26

- Sweep updates itself. It looks for a new version once a day (switch it off
  in Settings, App) or when you press **Check for updates**. The sidebar shows
  a new version with an **Install** button; nothing installs until you press
  it, and never during a scan or clean. Updates are signed and checked.
- Settings, App shows Sweep's version.
- Only the setup `.exe` is published from now on (no `.msi`). If you installed
  1.0.x from the `.msi`, uninstall it before installing 1.1.0.

## 1.0.1 — 2026-11-26

- A new logo: an African broom, a bundle of mint strands tied near the base.
  It is the app icon (installer, Start menu, taskbar, tray) and sits in the
  sidebar and at the top of the README.
- The name is set in Outfit (bundled with the app).
- Sweep is released under the MIT licence.

## 1.0.0 — 2026-11-26

The first release.

### What Sweep does

- Finds what dev projects can rebuild (`node_modules`, `target`, `.next`, `dist`,
  `build`, `.gradle`, `__pycache__`, `.venv`) in the folders you choose, checks
  each one is safe to remove (project marker beside it, nothing tracked by git,
  no links or protected folders), and frees the space in one click.
- Global caches of npm, pnpm, Yarn, Cargo, Gradle, pip and NuGet, cleaned with
  each tool's own command where there is one.
- Docker: dangling and unused images, stopped containers and the build cache,
  removed with `docker` itself.
- Android: unused emulators, system images no emulator uses, old build-tools.
- Recycle Bin mode and dry run.
- Runs in the tray, starts with Windows, rescans daily in the background and
  reminds you when enough can be reclaimed.
- Explore: browse any drive or folder by size, with a treemap, the largest
  files and a breakdown by type.

### New in 1.0

- A new look: a sidebar with Clean, Explore, History and Settings, in Sweep's
  own green-black and mint.
- Clean page: the reclaimable total up top, a bar split by kind, and search,
  kind filters, Ticked only, sorting and foldable groups to find specific items.
  Ticked items hidden by a filter or a folded group are always counted.
- The confirm dialog says exactly what will happen, including when some items
  are deleted for good even in Recycle Bin mode.
- History page: every clean, what it freed, what went to the Recycle Bin and
  what failed.
- Settings is a page: edits survive switching pages, a bar saves or discards
  them, and exclusions added from the Clean page meanwhile are kept.
- A Sweep app icon.
