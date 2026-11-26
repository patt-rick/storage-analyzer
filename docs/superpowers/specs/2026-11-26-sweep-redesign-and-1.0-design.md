# Sweep redesign and 1.0 release — design

Owner-approved 2026-11-26 in a visual brainstorm (mockups: `.superpowers/brainstorm/3599-1795701505/content/`, final ones `clean-page.html` and `other-pages-v2.html`). Owner said "go on and implement".

## Goals

1. Redesign the whole app: layout A (sidebar app), look "Sweep brand", flat pages.
2. Add a History page.
3. Finalise for 1.0: app icon, version 1.0.0, README + changelog, installer build, push to GitHub and publish a release with the installer.

Behaviour that exists today (scan, clean, safety rules, tray, Docker/Android/caches, Recycle Bin, Explore, the Clean find bar) must not change, except where this spec says so. The current test suite (150 frontend tests, the Rust tests) keeps passing, adapted only for markup that moved.

## Visual language

- Tokens (CSS custom properties in `src/styles/tokens.css`):
  - `--bg #0f1513` page, `--side #0a0f0d` title bar + sidebar, `--raised #141c19` floating surfaces only (dialogs, menus, save bar, tooltips), `--row #18221e` hover/zebra, `--line #22302a` hairlines.
  - `--text #e9f2ee`, `--muted #7f948c`, `--mint #3ee0a1` (accent, on-accent text `#05130d`), `--mint-soft #173028` (selected nav / chips), `--teal #2aa7c9`, `--amber #e6b450`, `--violet #b48cf2`, `--danger #f0646a`, `--ok` = mint, `--warn` = amber.
  - Kind colours: project folders mint, caches teal, Docker amber, Android violet.
  - Font: "Segoe UI Variable Text", "Segoe UI", system-ui; 13px base; `font-variant-numeric: tabular-nums` for sizes.
  - Radii 6 (controls) / 8 (rows, nav) / 12 (dialogs). Motion 120–180 ms ease, disabled under `prefers-reduced-motion`.
- **Flat rule (owner): no box inside a box.** Page content sits on `--bg`. A section is a small uppercase muted heading with a hairline under it. Lists run edge to edge with hairline row dividers. Stats are bare numbers separated by vertical hairlines. Only floating things get `--raised`.
- Focus: visible 2px mint outline (`:focus-visible`) on every control.
- Stylesheets split: `tokens.css`, `base.css` (reset, buttons, inputs, toggles, chips, segmented control, dialog, menu), `shell.css`, `clean.css`, `explore.css`, `history.css`, `settings.css`. Imported from `main.tsx`. `app.css` goes away.

## Shell

- `Titlebar`: 32px, `--side`, drag region, no app name (the sidebar shows the wordmark), min/max/close at the right; close hover red. Close still hides to tray.
- `Sidebar` (196px, `--side`): wordmark "● sweep" in mint, nav items Clean, Explore, History, and Settings pinned at the bottom. Each is a button with `aria-current="page"` when selected; nav is a `<nav aria-label="Sweep">`. Hints: Clean shows reclaimable size (from the Clean page), Explore shows a spinner while its scan runs, History shows total freed. Below 900px window width the sidebar collapses to a 56px icon rail (labels become `title`/`aria-label`).
- Pages stay mounted (`hidden` when not shown), as Clean and Explore do now. Tray "Rescan now" still switches to Clean.
- Icons: a small inline SVG set (`src/components/icons.tsx`): broom, grid, clock, gear, search, chevron, refresh, folder, file. No icon font, no new dependency.
- Window: `minWidth` stays 820; default 1100×720.

## Clean page

Same behaviour; new layout (see `clean-page.html`, flattened):

1. **Hero**: "You can reclaim" label, the reclaimable size large in mint, a sub-line "<ticked size> ticked · <n> of <m> items · <mode>" where mode is "Dry run" / "Recycle Bin mode" / nothing. Right side: Rescan (or Cancel scan / Stop after current items, as today) and the primary **Reclaim <size>** button (progress text while cleaning, as today). Settings button is gone from here (it's in the sidebar).
2. **Kind bar**: a 10px bar split by reclaimable bytes per kind in kind colours, with a legend "● Project folders 31.0 GB" etc. Only kinds present. Hidden while nothing is found.
3. **Find bar** (existing FindBar, restyled): search, kind chips (with a kind-colour dot), Ticked only (chip-style toggle), then right-aligned segmented controls for Group by (Project / Kind — moved here from the old toolbar) and Sort (Size / Oldest / Name), and Expand/Collapse all as two icon buttons with labels in `aria-label`. The mode banner ("Dry run is on…") moves into the hero sub-line. The hidden-ticked warning stays (amber text under the bar).
4. **List**: group header = bold row with chevron, checkbox, label, meta "n items · k ticked (size)", size; a hairline under it, no shaded box. Item row: checkbox, name + reason line, age, git badge (text colour only, no pill box), size with a thin size bar relative to the largest item in view. Ineligible rows dimmed. Row height stays 44 (group 34→40). Virtualisation unchanged.
5. **Summary after a clean / errors**: an inline status line under the find bar (mint for success, amber for partial, red for errors), not a box.
6. **Footer**: scanned-ago and roots on the left, "n folders couldn't be read" on the right.

**Confirm dialog** (raised surface): heading states the action and size ("Delete 18.6 GB permanently?", "Move 18.6 GB to the Recycle Bin?", "Dry run: check 18.6 GB?"), the existing explanatory text, the per-kind list with kind dots (expandable, as today), Cancel focused first, destructive button red for permanent delete, mint for recycle and dry run. Text and safety behaviour unchanged.

## Explore page

Same behaviour; layout (see `other-pages-v2.html`):
- Left column (228px, hairline on its right): "Drives" section, one row per drive with name, a used-space bar and "used of total"; selected drive has a mint inset bar. "Choose a folder…" row. Scan button (full width, mint). Progress bar + text. Exclusions (collapsible, as today). Scan summary as plain lines.
- Right: breadcrumb, folder list (edge to edge, hairlines, soft mint fill bar per row), then treemap (left) and Largest files / By type tabs (right, underline tabs) side by side.
- Treemap tile colours move to the brand palette.

## History page

Backend:
- `HistoryEntry` gains `run: Option<String>` (serde default, skip when None). `clean` generates one id per run and writes it on every entry.
- New command `get_history() -> Vec<HistoryEntry>` reads `history.jsonl` from the store dir; unreadable lines are skipped (counted in a `skipped` field: the command returns `{ entries, skipped }`). Missing file = empty. Newest first. Needs `HistoryEntry: Deserialize`.

Frontend (`src/history/`):
- `groupRuns(entries)`: entries with the same `run` form one clean; entries without a run are grouped by time, a new group when the gap to the previous entry exceeds 120 s or `dry_run` changes.
- Per clean: time, item count, mode (deleted / Recycle Bin / dry run / mixed), freed bytes (freed + partial freed), bytes moved to the bin, failed and skipped counts.
- Stats row: **Freed so far** (sum of freed bytes over real cleans), **Moved to the Recycle Bin** (sum, labelled as such — Sweep can't know if the bin was emptied), **Last clean** (relative day + time, items).
- List: one row per clean, newest first, expandable to its items (path, size, outcome; failures show the reason in amber). Dry runs show "would free X" in muted text and never count in totals.
- Refreshes when shown and after every clean (App bumps a `cleanCount` the Clean page reports).
- Empty state: "No cleans yet. What Sweep removes shows up here."
- Sidebar hint: "<freed> freed" once > 0.

## Settings page

The SettingsPanel becomes `src/settings/SettingsPage.tsx`, a page (not a modal), same fields and validation:
- Sections: Folders to scan (list + Add folder… + Add all drives), Rules (age days, folder names, paths), Cleaning (Recycle Bin toggle, Dry run toggle), App (Start with Windows toggle, reminder GB).
- Toggles are `role="switch"` buttons with `aria-checked`, labelled by their text.
- Loads on first show; a Save bar (raised, bottom) appears when the form differs from what's saved: "You have unsaved changes" + Discard + Save. Saving while a clean runs is disabled with the reason shown. Saved → the Clean page re-reads settings and reloads results (as today after Save). "Settings saved, but…" warnings shown inline on the page.
- Leaving the page with unsaved changes keeps them (page stays mounted); the Save bar is still there when you come back.
- Context-menu "Never sweep this" keeps writing path exclusions directly; the Settings page re-reads settings when it's shown, unless it has unsaved edits.

## App wiring

`App` holds: current page; `cleanStatus` {reclaimable, busy} reported by CleanView via a callback; `settingsRev` (bumped by SettingsPage on save, CleanView watches it to re-read settings and reload); `cleanRev` (bumped by CleanView after each clean, History watches it); `exploreScanning`. No global store library.

## Finalise

- **Icon**: an SVG mark — a mint rounded square on green-black with a stylised sweep stroke — at `src-tauri/icons/sweep.svg`; generate all sizes with `npx tauri icon`. Tray uses the default window icon (already wired). The sidebar wordmark dot uses the same mint.
- **Version 1.0.0** in `package.json`, `src-tauri/Cargo.toml`, `tauri.conf.json`.
- **README**: what Sweep does, screenshots-free feature list, install (download the installer from Releases), safety model in brief, build from source, tests. **CHANGELOG.md** with 1.0.0.
- **Installer**: `npm run tauri build` → NSIS setup .exe and MSI. Install it locally to confirm the app name/icon in toasts, Start menu and tray.
- **Publish**: push `master` to `origin`; create a GitHub release `v1.0.0` with the installer(s) attached and the changelog as notes. If the GitHub account can't create a release on the repo, stop there and report.

## Testing

- Every existing test keeps passing; tests whose selectors depended on the old modal Settings or old toolbar are updated to the new markup with the same assertions.
- New tests: Sidebar (nav, aria-current, hints, Rescan-from-tray switches page); SettingsPage (loads, dirty detection, Save bar, Discard, save while busy disabled, saved-but warning, switch roles); History grouping (`groupRuns` by run id, by gap, dry runs excluded from totals, partial outcomes) and HistoryPage (empty state, expand, refresh on `cleanRev`); Rust: `get_history` reads/skips bad lines/missing file, run id written per clean; kind bar sums.
- `tsc`, `vitest`, `cargo test`, `vite build`, `tauri build` all pass. Final Opus review before reporting.

## Out of scope

Light theme, localisation, auto-update, code signing (the installer will be unsigned: SmartScreen will warn; say so in the README).
