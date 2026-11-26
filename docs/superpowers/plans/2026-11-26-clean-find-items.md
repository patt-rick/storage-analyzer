# Clean tab: finding things to delete — implementation plan

Owner asked (2026-11-26): "it's hard to locate specific things to delete". They chose all four of: search box, collapsible groups, sort options, quick filters. Frontend only (no Rust change). Branch `feat/clean-find`, worktree `../sweep-find`.

## Behaviour

A second toolbar row ("find bar") under the existing Group-by toolbar:

`[Search…            ] Show: All · Project folders · Caches · Docker · Android   [ ] Ticked only   Sort: Size · Oldest · Name   Expand all / Collapse all`

1. **Search** (`<input type="search" aria-label="Search">`). Case-insensitive substring; whitespace-separated terms must all match (AND). Haystack per candidate: `project`, `folder`, `path`, `reason`, `note`, `tickReason`, and for Docker the item labels (`docker.items[].labels`, check the real `DockerItem` shape). Path separators are normalised (`/` → `\`) in both query and haystack. Escape clears the box.
2. **Kind filter**: single-select chips. "All" plus one chip per kind present in the scan (hidden when absent). Kinds: `projectFolder`→"Project folders", `cache`→"Caches", `docker`→"Docker", `android`→"Android". If the chosen kind disappears after a rescan, fall back to All.
3. **Ticked only**: a checkbox. When switched on it snapshots the ids ticked at that moment and shows only those (intersected with current candidates). Unticking a row in this mode keeps it on screen (unticked) so a mis-click can be undone. Switching off drops the snapshot. A rescan/reload switches it off.
4. **Sort**: Size (default; current behaviour: groups by total desc, items by size desc), Oldest (items by `lastTouched` asc, null last; groups by their oldest item asc, groups with no dates last), Name (items by title shown in the row, groups by label, `localeCompare` with `sensitivity: "base"`, `numeric: true`). Ties fall back to size desc then id, so order is stable.
5. **Collapsible groups**: each group row gets a disclosure button (chevron, `aria-expanded`, `aria-label="Open <label>"/"Close <label>"`); clicking the label text toggles too. Groups start **collapsed**. Collapsed state = a `Set` of *expanded* keys, per Group-by mode (`project` and `kind` keep separate sets), surviving rescans (keys are stable: project path / folder name / fixed keys). While a search or Ticked-only is active, every group with matches is shown open regardless (user is looking for something). Expand all / Collapse all act on the groups currently shown.
6. **Group row shows ticked amount**: `"<ticked size> of <total> ticked · N items"` or just total + count when none ticked, so collapsed groups still reveal what will go. Totals and the group checkbox are over the **visible** (filtered) items of the group: the group checkbox ticks/unticks only what's shown, and its `aria-label` stays `All in <label>`.
7. **Hidden ticked items warning**: when a filter (search, kind, ticked-only can't hide ticked ones) hides ticked items, the find bar shows `"N ticked items not shown: they will still be cleaned"` with a "Show all" link that clears search and kind. The Reclaim button, summary totals and the confirm dialog are unchanged: they still cover the whole selection (the dialog lists every item, which is the safety net).
8. **Empty state**: when filters leave nothing, the list area says `No items match.` with a "Clear filters" button.
9. Filter/sort/search/expanded state lives in `CleanView` React state (not persisted). Not reset by a clean; search/kind kept across rescans.

## Code

- `src/clean/find.ts` (new, pure, unit-tested):
  - `type SortBy = "size" | "oldest" | "name"`, `type KindFilter = "all" | CandidateKind`
  - `matches(c, query): boolean`
  - `filterCandidates(cands, { query, kind, only?: ReadonlySet<string> }): Candidate[]`
  - `kindsPresent(cands): CandidateKind[]` (fixed order)
  - `hiddenTicked(all, shown, selection): Candidate[]` (eligible + ticked + not shown)
- `src/clean/grouping.ts`:
  - `groupCandidates(cands, by, sort = "size")` — sorting per above. Item title for Name sort reuses the row's rule (`named ? folder : project`) — move that rule into an exported `rowTitle(c, by)` used by `CandidateList`.
  - `flatten(groups, isOpen: (key) => boolean = () => true)` — items only for open groups.
  - `Group` gains nothing; ticked size computed in the row from `selection`.
- `src/clean/CandidateList.tsx`: `GroupRow` gets `open`, `onToggleOpen`, `count`, ticked bytes; chevron button. Virtualizer keys: use `getItemKey` = group key / candidate id so collapse doesn't recycle wrong rows. `estimateSize` unchanged.
- `src/clean/FindBar.tsx` (new): the controls in "Behaviour" 1–5 + the hidden-ticked note; controlled by props.
- `src/clean/CleanView.tsx`: state (`query`, `kind`, `tickedOnly: Set|null`, `sort`, `expanded: Record<GroupBy, Set<string>>`), memo chain `cands → filtered → groups(sort) → rows(open)`. `onToggleGroup` already receives the group's (now filtered) candidates. Reset `tickedOnly` when `scan.result?.scanId` changes or a reload replaces candidates.
- `src/app.css`: `.find-bar` (wraps), `.chip`, `.chip.active`, `.group-row button.disclosure`, `.empty`.

## Tests (vitest, jsdom)

- `find.test.ts`: AND terms, case, `/` vs `\`, Docker labels, kind filter, `only` snapshot, `hiddenTicked` excludes ineligible.
- `grouping.test.ts`: oldest/name sort for items and groups, null dates last, stable ties; `flatten` omits items of closed groups.
- `CleanView.test.tsx`: existing tests that touch item rows first expand (helper `openAll()` clicks Expand all) — keep their assertions otherwise. New: groups start collapsed and show ticked amount; search filters rows and opens matching groups; group checkbox ticks only visible items; hidden-ticked warning appears and "Show all" clears it; Ticked-only keeps an unticked row visible; Reclaim still sends ticked ids hidden by a filter; kind chip shown only when that kind is present; empty state.

## Verify

`npx tsc --noEmit`, `npx vitest run`, `npx vite build`. Then run the worktree build briefly to eyeball (only after the owner's running dev session is closed, or on another port — dev port 1420 is taken by the owner's session, so verify by tests + build only and tell the owner to restart to see it).

## Out of scope

Persisting filter/sort between launches; Explore tab; Rust changes.

## Opus plan review — folded in (supersedes the above where they differ)

1. Hidden-ticked warning is computed always (any filter, incl. Ticked-only: rows pre-ticked mid-scan aren't in the snapshot). "Show all" clears search, kind and Ticked-only.
2. Groups start **open** (today's view). State is a per-mode Set of *collapsed* keys. A collapsed group row still shows ticked size and count, so nothing ticked is invisible without a trace.
3. Ticked-only resets only when `scan.result?.scanId` changes (result identity changes on every batch).
4. The chosen kind is never overwritten; its chip stays shown while selected even if that kind is absent (then the empty state shows).
5. No forced-open: starting a search (query empty → non-empty) or turning Ticked-only on clears the collapsed set for the current mode; after that the chevrons work normally.
6. Empty state only when a filter is active and the scan has candidates but none pass.
7. Virtualizer `getItemKey` with prefixed keys (`g:`/`i:`), memoised on `rows`.
8. Group checkbox `aria-label` is `All shown in <label>` while a filter is active; disclosure button has a stable name (`<label>`) plus `aria-expanded`.
9. Escape in the search box clears it and stops propagation (useModal listens on window).
10. `flatten`/`groupCandidates` defaults stay all-open / size; existing callers (ConfirmDialog, CandidateList tests) unchanged.

## Opus review of the finished work — folded in

- Group label is its own ellipsised span with a `title`; the meta text can shrink.
- The not-shown warning also counts ticked items inside closed groups (it compares against the rows on screen).
- Ticked-only resets when a *different* scan settles, so a refused Rescan keeps it.
- The warning is plain text (no `role="status"`), so it doesn't chatter during a scan.
- Search text is cached per candidate and covers project, folder, path and Docker tags only (reasons like "Not touched in 90 days" matched nearly every row).
- Any change of search text or kind opens every group.
