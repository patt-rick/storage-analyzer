# Sweep redesign and 1.0 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** Implement `docs/superpowers/specs/2026-11-26-sweep-redesign-and-1.0-design.md`: sidebar shell, brand look, flat pages, History page, Settings page, then icon/1.0/README/installer/release.

**Architecture:** Restyle existing React components in place; new shell components (`Sidebar`, `icons`), new pages (`settings/SettingsPage`, `history/*`), one new Tauri command (`get_history`) plus a run id on history entries. Cross-page coordination through small callbacks/revision counters held in `App`. CSS split into token + per-area files.

**Tech Stack:** Tauri 2, Rust, React 19, TypeScript, Vite, Vitest + Testing Library.

Branch: `feat/redesign` off `master` (d50ab51). Commit after each task. Run `npx tsc --noEmit && npx vitest run` after every frontend task, `cargo test` (in `src-tauri`) after backend tasks.

---

### Task 1: Tokens and stylesheet split (no visual regressions in behaviour)

**Files:** Create `src/styles/{tokens,base,shell,clean,explore,history,settings}.css`; delete `src/app.css`; modify `src/main.tsx` imports.

- [ ] Move rules from `app.css` into the area files; replace colours with tokens from the spec (`--bg --side --raised --row --line --text --muted --mint --mint-soft --teal --amber --violet --danger`, plus `--ok: var(--mint)`, `--warn: var(--amber)`, `--accent: var(--mint)`, `--on-accent: #05130d`, `--kind-project/cache/docker/android`).
- [ ] `base.css`: buttons (`button` neutral transparent with `--line` border; `.primary` mint; `.danger` red; `.ghost`), inputs/textarea on `--bg`, `:focus-visible { outline: 2px solid var(--mint); outline-offset: 2px }`, `.chip`, `.seg` segmented control, `.switch` toggle (36×20), `.sec` section heading (11px uppercase muted, hairline below), dialog (`.modal` on `--raised`, radius 12), `.context-menu` on `--raised`, `@media (prefers-reduced-motion: reduce) { * { transition: none !important; animation: none !important } }`.
- [ ] Font stack `"Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif`.
- [ ] Verify: `npx vitest run` green (tests don't depend on CSS), `npm run build` green. Commit `style: design tokens and per-area stylesheets`.

### Task 2: Icons and Sidebar shell

**Files:** Create `src/components/icons.tsx`, `src/components/Sidebar.tsx`, `src/components/Sidebar.test.tsx`; modify `src/App.tsx`, `src/components/Titlebar.tsx`, `src/App.test.tsx`.

- [ ] `icons.tsx`: `export function Icon({ name, size = 16 }: { name: IconName; size?: number })` rendering inline 24-viewBox SVG paths (stroke `currentColor`, width 1.75, `aria-hidden`), names: `broom grid clock gear search chevron refresh folder file expand collapse`.
- [ ] `Sidebar` props: `{ page: Page; onPage(p: Page): void; hints: { clean?: string; explore?: "busy"; history?: string } }`, `type Page = "clean" | "explore" | "history" | "settings"` exported from `src/pages.ts`. Markup: `<nav aria-label="Sweep" className="sidebar">` → wordmark `<div className="wordmark">● sweep</div>`, buttons with `aria-current={page===id ? "page" : undefined}`, label span, hint span (`aria-hidden` spinner for busy, text otherwise; the button's accessible name stays the label). Settings in a bottom group.
- [ ] Collapse: CSS `@media (max-width: 900px)` hides labels/hints/wordmark text; buttons keep `aria-label`.
- [ ] `App`: replace tab bar with `<div className="shell"><Sidebar/><div className="pages">…</div></div>`; four `<main hidden>` panels with `aria-label`. Keep `onRescanRequested → setPage("clean")`. Titlebar: drop the name text, keep drag region and buttons.
- [ ] Tests (`Sidebar.test.tsx`): clicking History calls `onPage("history")`; current page has `aria-current="page"`; clean hint text shown. `App.test.tsx`: update tab-based tests to nav buttons; rescan-from-tray shows Clean.
- [ ] Commit `feat(ui): sidebar shell`.

### Task 3: History backend

**Files:** Modify `src-tauri/src/store.rs`, `src-tauri/src/clean_cmds.rs`, `src-tauri/src/lib.rs` (register command); `src/api.ts`.

- [ ] Test first in `store.rs` tests: `read_history` returns entries newest first; skips a garbage line and counts it; missing file → empty, 0 skipped; an old line without `run` parses with `run: None`.
- [ ] `HistoryEntry`: add `#[derive(Deserialize)]`, `#[serde(default, skip_serializing_if = "Option::is_none")] pub run: Option<String>`.
- [ ] `Store::read_history(&self) -> io::Result<(Vec<HistoryEntry>, usize)>`: read `history.jsonl` (NotFound → empty), parse each non-empty line with `serde_json::from_str`, count failures, reverse.
- [ ] `HistoryLog` gets a `run: String` (new uuid-like id from `now_secs()` + a counter/random, e.g. `format!("{:x}-{:x}", now_millis, std::process::id())` — unique enough per run; use existing `uuid` crate if already a dependency) written on every entry. Test: two records from one `HistoryLog` share a run id.
- [ ] Command `#[tauri::command] pub async fn get_history(state) -> Result<HistoryPage, String>` with `#[derive(Serialize)] #[serde(rename_all="camelCase")] struct HistoryPage { entries: Vec<HistoryEntry>, skipped: usize }`; run the read on `spawn_blocking`. Register in `lib.rs` invoke handler.
- [ ] `api.ts`: `HistoryEntry { at: number; path: string; outcome: CleanOutcome; dryRun: boolean; run?: string }`, `api.getHistory()`. Reuse the existing outcome type used by `CleanItemResult["outcome"]`.
- [ ] `cargo test` green. Commit `feat(history): read the clean log; one run id per clean`.

### Task 4: History grouping logic

**Files:** Create `src/history/runs.ts`, `src/history/runs.test.ts`.

```ts
export interface Run { key: string; at: number; dryRun: boolean; items: HistoryEntry[];
  freed: number; binned: number; wouldFree: number; failed: number; skipped: number; partial: number }
export function groupRuns(entries: HistoryEntry[]): Run[]   // input newest first; output newest first
export function totals(runs: Run[]): { freed: number; binned: number; cleans: number; since: number | null }
```
- Same `run` → one Run. No `run`: start a new Run when the previous entry (in time order) had a run id, differs in `dryRun`, or is more than 120 s away.
- freed = Σ freed.bytes + partial.freed (non-dry); binned = Σ recycled/partlyRecycled bytes; wouldFree = Σ dryRun bytes; counts by status.
- `totals` ignores dry-run runs; `cleans` counts non-dry runs.
- [ ] Tests: grouping by id; legacy grouping by gap and by dry-run switch; totals exclude dry runs; partial counted in freed; recycled only in binned. Commit.

### Task 5: History page

**Files:** Create `src/history/HistoryPage.tsx`, `src/history/HistoryPage.test.tsx`, styles in `history.css`.

- [ ] Props `{ active: boolean; rev: number; onTotal(freed: number): void }`. Loads via `api.getHistory()` when `active` becomes true or `rev` changes (and once on mount, for the sidebar hint). Error → inline red line with Retry. `skipped > 0` → muted note "n lines of the log couldn't be read".
- [ ] Stats row (three `.stat` blocks): Freed so far, Moved to the Recycle Bin, Last clean (`timeAgo` + `HH:MM`, item count) — dry-run-only history shows "—".
- [ ] `.sec` "Cleans"; each run a row button (`aria-expanded`) with date/time, "n items · mode", amber "k failed", size (dry run: muted "would free X"). Expanded: item lines (path, size, outcome text; failed/partial show reason in amber). Show first 50 items of a run + "and N more".
- [ ] Empty: "No cleans yet. What Sweep removes shows up here."
- [ ] Tests: empty state; renders totals; expand shows items; refetch on rev change; dry run shows "would free". Commit.

### Task 6: Settings page

**Files:** Create `src/settings/SettingsPage.tsx`, `src/settings/SettingsPage.test.tsx` (port assertions from `src/clean/SettingsPanel.test.tsx`), `src/components/Switch.tsx`; delete `src/clean/SettingsPanel.tsx` and its test after porting.

- [ ] Props `{ active: boolean; busy: boolean; onSaved(s: Settings, warning?: string): void }`.
- [ ] Load when first active and whenever it becomes active while not dirty. Keep form state `{ s, names, paths, remind }`; `saved` snapshot; `dirty` = normalised form ≠ saved.
- [ ] Sections `.sec`: Folders to scan / Rules / Cleaning / App, rows edge to edge. `Switch`: `<button role="switch" aria-checked aria-labelledby>`.
- [ ] Save bar (`role="region" aria-label="Unsaved changes"`) when dirty: Discard (reset to saved), Save (disabled when busy, with "A clean is running" text). Same save/normalise/`SAVED_BUT` logic as SettingsPanel. On success: snapshot = next, `onSaved(next, warning?)`.
- [ ] Load error → error line + Retry (no form, as today's rule: never edit defaults).
- [ ] Tests: ported ones + dirty/discard + busy disables Save + switch toggles dryRun. Commit.

### Task 7: Clean page redesign

**Files:** Modify `src/clean/CleanView.tsx`, `SummaryBar.tsx` (→ hero), `FindBar.tsx`, `CandidateList.tsx`, `ConfirmDialog.tsx`, `ContextMenu.tsx`; create `src/clean/KindBar.tsx` (+ test); tests updated.

- [ ] `CleanView` props: `{ settingsRev: number; onStatus(s: { reclaimable: number; busy: boolean }): void; onCleaned(): void }`. Remove Settings button + SettingsPanel; when `settingsRev` changes: re-read settings and `scan.reload()`. Call `onCleaned()` after each finished clean (both own and attached). Report status in an effect.
- [ ] Hero (rename `SummaryBar` → `Hero`): label, big mint size (`data-testid="reclaimable"` kept), sub-line with `data-testid="selected"` on ticked size, item counts, mode text ("Dry run: nothing will be deleted" / "Recycle Bin mode"); buttons as today.
- [ ] `KindBar({ cands })`: sums eligible sizes per kind; renders segments (`role="img"` with `aria-label` listing kinds+sizes) and legend; nothing when total 0. Test the sums/labels.
- [ ] FindBar: add Group by segmented control (props `groupBy`, `onGroupBy`), kind dots, icon buttons for expand/collapse (`aria-label="Expand all"/"Collapse all"`, keep names so tests hold), Ticked only as chip-styled label+checkbox (keep accessible name "Ticked only").
- [ ] CandidateList: group row 40px, chevron icon, no shaded background; item row adds size bar (`width = size / maxSize` of rows in the list); badge text only.
- [ ] Status line for summaries/errors under the find bar; footer as spec.
- [ ] ConfirmDialog heading per spec ("Delete X permanently?", "Move X to the Recycle Bin?", "Dry run: check X?") — keep dialog accessible name starting with the existing words? Update the tests' `confirm()` helper regex to `/^(Delete|Move|Dry run)/`. Kind dots in the list.
- [ ] Commit.

### Task 8: Explore page restyle

**Files:** Modify `src/explore/ExploreView.tsx`, `Treemap.tsx` (palette), tests as needed.

- [ ] Replace rail + side with one left column: `.sec` Drives; per drive a `button.drive` (name, used bar, "used of total"), `aria-pressed` when selected; "Choose a folder…" button row; Scan button; progress; Exclusions `<details>`; summary as plain lines. Keep handler logic identical.
- [ ] Right: breadcrumb, `.folder-list`, then `.explore-bottom` grid (treemap | tabs). Tabs underline style.
- [ ] Prop `onScanning(b: boolean)` for the sidebar hint.
- [ ] Treemap colours: cycle `--mint`-family dark tints (`#1e5c45 #1c4f5e #5c4a1f #3d2f5c #2b4a3a #24425a`).
- [ ] Update tests whose queries used the rail (`title`/`aria-label`). Commit.

### Task 9: App wiring

- [ ] `App` state: `page`, `cleanStatus`, `settingsRev`, `cleanRev`, `exploreBusy`, `historyFreed`; pass props; sidebar hints: clean `humanSize(reclaimable)` when > 0, explore busy, history `${humanSize(freed)} freed` when > 0.
- [ ] Settings `onSaved` → `settingsRev++`, warning shown on Clean page error line (pass `settingsWarning` prop or keep in App and show on Settings page inline — choose: show inline on Settings page; Clean only reloads).
- [ ] Tests: saving settings reloads Clean (port "saving settings reloads the results" test to App level or keep in CleanView via settingsRev prop change). Commit.

### Task 10: Live check and Opus review of the redesign

- [ ] `npm run tauri dev`: look at every page at 1100×720 and 820 wide; take screenshots via the window (PowerShell `CopyFromScreen`) for the review.
- [ ] Opus review (read-only) of the diff; fold findings in. Commit.

### Task 11: Icon

- [ ] Write `src-tauri/icons/sweep.svg` (1024 box: rounded square `#0f1513`, mint `#3ee0a1` broom/sweep arc + three motion strokes). `npx tauri icon src-tauri/icons/sweep.svg` (writes all sizes into `src-tauri/icons`). Check the 32px PNG reads at small size. Commit.

### Task 12: 1.0, README, changelog

- [ ] Version `1.0.0` in `package.json`, `src-tauri/Cargo.toml` (then `cargo check` to update `Cargo.lock`), `src-tauri/tauri.conf.json`.
- [ ] README rewrite per spec (keep the accurate cache/Docker/Android tables); unsigned-installer SmartScreen note. `CHANGELOG.md` 1.0.0. Commit.

### Task 13: Installer and release

- [ ] `npm run tauri build` → `src-tauri/target/release/bundle/{nsis,msi}/`. Install the NSIS build, launch, check name/icon in Start menu, tray, toast. Uninstall not required.
- [ ] Final Opus review of everything since d50ab51; fold in; re-run all checks.
- [ ] Merge `feat/redesign` into `master` (fast-forward), `git push origin master`, tag `v1.0.0`, push tag, `gh release create v1.0.0 <setup.exe> <msi> --title "Sweep 1.0.0" --notes-file <changelog section>`. If gh lacks permission, report it.

---

## Opus plan review — folded in (supersedes the tasks above where they differ)

1. **Settings Save merges exclusions added elsewhere.** On Save, re-read `getSettings()`; any path/name exclusion present now but not in the page's `saved` snapshot (e.g. "Never sweep this" from the context menu) is unioned into what's saved. Test it.
2. **Save is disabled while a scan *or* a clean runs** (`busy = scanning || cleaning`), with the reason shown. CleanView's settingsRev reload therefore never hits a live scan.
3. **Tray "Rescan now"** switches to Clean and scans with the saved settings (unsaved Settings edits stay on that page); still ignored while the confirm dialog is open or busy. The old "ignored while Settings is open" test is replaced by one for this.
4. **Confirm heading never over-promises the bin:** dry run → "Dry run: check X?"; recycle with nothing that must be deleted → "Move X to the Recycle Bin?" (mint button); recycle with tool-cleaned caches or Docker → "Clean X? Some items are deleted permanently" (red button); otherwise "Delete X permanently?" (red). Tests' `confirm()` regex updated.
5. `onCleaned()` in `reclaim`'s `finally` and in the attached clean's `ended()`.
6. **History read is capped:** `get_history` streams the file, returns totals over *all* lines (`freed`, `binned` over non-dry entries) plus the newest 5,000 entries and `truncated: bool`. The page uses the Rust totals for Freed/Bin, and groups only the returned entries.
7. A final line with no trailing `\n` (being written) is ignored, not counted as skipped.
8. Items skipped with reason "Stopped by you" are counted as "not started", not in the clean's item count.
9. Run id = `format!("{:x}-{:x}-{:x}", millis, pid, counter)` with a process-wide `AtomicU64` counter; no uuid crate.
10. Release: check `gh api repos/patt-rick/storage-analyzer --jq .permissions` (switch account if needed) **before** tagging; create the tag via `gh release create --target master` only once permitted. README links to `patt-rick/storage-analyzer` releases.
11. Also bump `package-lock.json`; keep bundle targets `["nsis", "msi"]`; run `tauri icon` with `-o src-tauri/icons` and delete generated `android/`/`ios/` folders; set `backgroundColor` to `#0f1513`.
12. `App.test.tsx` mock grows (`api.getHistory`, `getSettings`, …); CleanView settings tests (load error + Retry, save reloads, cancel doesn't) are ported to SettingsPage/App tests.
- Minor: Save bar lives inside the Settings `<main>` (not portalled); Clean's `<main>` stays first in the DOM (useModal focus fallback); KindBar sums eligible sizes like `totals.reclaimable`; at least one test checks nav buttons keep accessible names.
