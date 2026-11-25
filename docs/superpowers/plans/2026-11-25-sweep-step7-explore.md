# Sweep Step 7: Explore Tab (React Port) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Bring back the Explore tab, the storage analyzer Sweep grew from, ported from the old vanilla TypeScript views (in git at `38ad189^:src/`) to React with the same behaviour:
- a drive list and "choose folder";
- a scan with exclusions (system files toggle plus custom name patterns);
- progress and a summary;
- breadcrumb navigation, a folder tree list (drill into folders), a squarified treemap, and "Largest files" / "By type".
- Right-click anything to reveal it in Explorer.

The Clean tab stays the default.

**Architecture:**
- The Rust Explore commands (`scan`, `get_children`, `get_treemap`, `get_largest_files`, `get_type_breakdown`, `list_drives`, `open_in_explorer`, plus the `scan-progress` event) stay as they are, except for one memory change (Decision 4).
- The frontend gains `src/explore/`:
  - `squarify.ts`: pure layout, ported unchanged and unit-tested.
  - `Treemap.tsx`: a canvas, redrawn on resize through `ResizeObserver`.
  - `ExploreView.tsx`: drive rail, sidebar, breadcrumb, tree, treemap, tabs.
  - `exclusions.ts`: the old localStorage keys and system list.
- `App.tsx` gains a tab bar. Both tabs stay mounted and the inactive one is hidden, so switching tabs never loses a scan or a selection.

**Tech Stack:** React 19, Vitest, Tauri 2.12.7. No new packages.

**Spec:** `docs/superpowers/specs/2026-11-24-sweep-design.md`. The relevant parts:
- UI: "Explore: the existing tree, treemap, largest files and by-type views, ported to React with the same behaviour".
- Architecture: the ★ Explore modules kept unchanged.
- Migration: "Until step 7 the Explore tab is hidden; the old vanilla views stay in git history for reference during the port".
- Idle footprint.

Build step 7 of 7.

**Source of truth:** `feat/sweep-step6` at `c967e78`.

## Decisions

1. **Same behaviour as the old views.** Ported one for one:
   - The drive pills preselect the first drive, with a tooltip "`C:\ — X free / Y`".
   - The system-excludes list and its default (on).
   - Custom patterns are split on newline or comma, and the count is shown.
   - The same localStorage keys, `sa.exclude.system` and `sa.exclude.custom`, so the old preference carries over.
   - The tree shows at most 500 rows, then "…and N smaller items". 📁/📄 icons. Size bars relative to the largest child. Only folders with children drill in. Right-click reveals.
   - The treemap shows at most 150 tiles, in the old palette, with labels when a tile is big enough and "Nothing to display" when empty. Clicking a folder tile drills in, right-clicking reveals, and hovering shows name and size.
   - The breadcrumb goes from the scan root down; any segment navigates.
   - Largest files shows 50; By type shows bars relative to the total.
   - Progress shows files, size, skipped and excluded counts. The bar is relative to the drive total. The summary keeps the same lines.
2. **Escaping:** React escapes text, so the old `escapeHtml` helpers aren't needed.
3. **Tabs:** "Clean" and "Explore" buttons (`role="tab"`, `aria-selected`) under the title bar. Clean is the default. Both views stay mounted.
4. **Memory (spec: idle footprint):**
   - An Explore scan holds the whole file tree in the Rust process. With Sweep living in the tray, it would stay resident after the window closes. So when the main window is destroyed, Sweep drops the held Explore scan (`ScanState` cleared).
   - A scan still running at that moment doesn't store its result. A generation counter bumped on clear tells the scan its result is no longer wanted.
   - Reopening the window shows Explore empty, ready to scan again.
   - Tested at the `ScanState` level (`clear`, and storing with a stale generation).
5. **Explore scans and Clean.** An Explore scan only reads, so it may run while a Clean scan or clean runs (as before). It isn't part of the `busy` claim, and it doesn't change the tray reminder.
6. **Treemap in tests.** jsdom has no canvas 2D context. `Treemap` draws only when `getContext("2d")` returns one, and the layout and hit-test logic it uses are pure (`squarify.ts`, `hitTest`), so they are tested directly.

## Tasks

- [ ] **Task 1: `squarify.ts` + tests.** Port `squarify`/`layoutRow` and `hitTest`. Tests:
  - Areas are proportional to sizes, and the rectangles fill the space without overlap (sum of areas ≈ space area; every rectangle inside the space).
  - Zero-size items are dropped.
  - Empty input gives `[]`.
  - `hitTest` finds the tile under a point.
- [ ] **Task 2: Rust memory hygiene.**
  - `ScanState { generation }`, `clear()`, and storing only for the current generation.
  - `lib.rs`: on the main window's `WindowEvent::Destroyed`, clear the Explore scan state.
  - Unit tests for `clear` and for the stale-generation store.
- [ ] **Task 3: `api.ts` Explore calls and types** (`ScanSummary`, `NodeView`, `TreemapItem`, `FileView`, `CategoryUsage`, `ScanProgress`, `onScanProgress`). `exclusions.ts` with load/save and the effective list, with tests.
- [ ] **Task 4: `ExploreView.tsx`, `Treemap.tsx`, CSS.** Tests with a mocked `api`:
  - Drives listed, first preselected.
  - Scan sends the effective excludes.
  - The summary is shown.
  - Tree rows: a folder drills (breadcrumb updates and `getChildren` is called with its path), a file doesn't, and right-click reveals.
  - The 500-row cap.
  - Largest/By type tabs.
  - Exclusion prefs persist.
  - Choose folder uses the dialog.
- [ ] **Task 5: `App.tsx` tabs** and tests (Clean default, Explore reachable, both stay mounted).
- [ ] **Task 6: README, verification, review.**
  - The README's Explore section.
  - Full checks plus `npx tauri build --debug --no-bundle`.
  - Opus review of the finished work, folded in.
  - Update the progress memory. Then the final report.
