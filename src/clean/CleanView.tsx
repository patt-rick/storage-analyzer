import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, events, type Candidate, type CleanItemResult, type Settings } from "../api";
import { humanSize, timeAgo } from "../format";
import { CandidateList } from "./CandidateList";
import { ConfirmDialog } from "./ConfirmDialog";
import { ContextMenu } from "./ContextMenu";
import { FindBar } from "./FindBar";
import { filterCandidates, hiddenTicked, isFiltering, kindsPresent, type KindFilter, type SortBy } from "./find";
import { flatten, groupCandidates, noun, totals, type GroupBy } from "./grouping";
import { Hero } from "./Hero";
import { KindBar } from "./KindBar";
import { Icon } from "../components/icons";
import { useScan } from "./useScan";

function freedOf(r: CleanItemResult): number {
  const o = r.outcome;
  if (o.status === "freed" || o.status === "dryRun") return o.bytes;
  if (o.status === "partial") return o.freed;
  return 0;
}

/**
 * One line for a finished clean. The mode comes from the outcomes (the
 * backend can force a dry run); `dryRun`, the mode the user confirmed, only
 * when they can't tell (all skipped, or none). `items` (the confirmed ones)
 * decide "folders" or "items".
 */
export function cleanSummary(results: CleanItemResult[], confirmedDryRun: boolean, items: Candidate[] = []): string {
  const folders = (n: number) => `${n} ${noun(items, n)}`;
  const count = (...st: string[]) => results.filter((r) => st.includes(r.outcome.status)).length;
  const dryRun =
    count("dryRun") > 0
      ? true
      : count("freed", "partial", "failed", "recycled", "partlyRecycled") > 0
        ? false
        : confirmedDryRun;
  const bytes = humanSize(results.reduce((s, r) => s + freedOf(r), 0));
  const done = count("freed", "dryRun");
  const partial = count("partial");
  const failed = count("failed");
  const skipped = count("skipped");
  const recycled = count("recycled", "partlyRecycled");
  const partlyRecycled = count("partlyRecycled");
  const recycledBytes = humanSize(
    results.reduce(
      (s, r) => s + (r.outcome.status === "recycled" || r.outcome.status === "partlyRecycled" ? r.outcome.bytes : 0),
      0,
    ),
  );
  // Recycled items free no space until the bin is emptied: said apart.
  const toBin = recycled ? `moved ${recycledBytes} from ${folders(recycled)} to the Recycle Bin` : "";
  const head = dryRun
    ? done + partial
      ? `Dry run: would free ${bytes} from ${folders(done + partial)}`
      : "Dry run: nothing would be freed"
    : done + partial
      ? `Freed ${bytes} from ${folders(done + partial)}${toBin && `; ${toBin}`}`
      : toBin
        ? `${toBin[0].toUpperCase()}${toBin.slice(1)} (the space comes back when the bin is emptied)`
        : "Nothing was freed";
  const tail = [
    partial && `${partial} partly freed`,
    partlyRecycled && `${partlyRecycled} partly moved`,
    failed && `${failed} failed`,
    skipped && `${skipped} skipped`,
  ].filter(Boolean);
  return tail.length ? `${head}; ${tail.join(", ")}.` : `${head}.`;
}

// Windows paths: compare case-insensitively, ignoring separators style and a trailing slash.
const samePath = (a: string, b: string) => {
  const norm = (p: string) => p.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
  return norm(a) === norm(b);
};

/** What the user saw in the confirm dialog: exactly this is cleaned, in this mode. */
interface Confirming {
  scanId: string;
  items: Candidate[];
  dryRun: boolean;
  /** Recycle Bin mode, as the dialog said. */
  recycle: boolean;
}

export interface CleanStatus {
  reclaimable: number;
  /** A scan or clean runs. */
  busy: boolean;
}

export function CleanView({
  settingsRev = 0,
  settingsDirty = false,
  onStatus,
  onCleaned,
}: {
  /** Bumped when Settings saved: re-read them and reload the results. */
  settingsRev?: number;
  /** Settings has unsaved edits: they don't apply here until saved. */
  settingsDirty?: boolean;
  onStatus?: (s: CleanStatus) => void;
  /** A clean ended (even one that failed part way: items may be gone). */
  onCleaned?: () => void;
} = {}) {
  const scan = useScan();
  const [groupBy, setGroupBy] = useState<GroupBy>("project");
  const [settings, setSettings] = useState<Settings | null>(null);
  const [confirming, setConfirming] = useState<Confirming | null>(null);
  const [cleaning, setCleaning] = useState<{ done: number; total: number } | null>(null);
  const [summary, setSummary] = useState<{
    results: CleanItemResult[];
    dryRun: boolean;
    notes: string[];
    items: Candidate[];
  } | null>(null);
  const [menu, setMenu] = useState<{ c: Candidate; x: number; y: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [stopping, setStopping] = useState(false);
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<KindFilter>("all");
  // Ticked-only: the ids ticked when it was switched on, so unticking a row keeps it on screen.
  const [only, setOnly] = useState<ReadonlySet<string> | null>(null);
  const [sort, setSort] = useState<SortBy>("size");
  // Collapsed group keys, per grouping (keys survive rescans).
  const [collapsed, setCollapsed] = useState<Record<GroupBy, ReadonlySet<string>>>({
    project: new Set(),
    kind: new Set(),
  });

  useEffect(() => {
    void api.getSettings().then(setSettings, (e) => setError(String(e)));
  }, []);

  const now = Math.floor(Date.now() / 1000);
  const cands = scan.result?.candidates ?? [];
  const filter = useMemo(() => ({ query, kind, only }), [query, kind, only]);
  const filtering = isFiltering(filter);
  const shown = useMemo(() => filterCandidates(cands, filter), [cands, filter]);
  const groups = useMemo(() => groupCandidates(shown, groupBy, sort), [shown, groupBy, sort]);
  const closed = collapsed[groupBy];
  const rows = useMemo(() => flatten(groups, (k) => !closed.has(k)), [groups, closed]);
  // Ticked items not on screen (filtered out, or in a closed group): Reclaim still cleans them.
  const hidden = useMemo(() => {
    const onScreen = rows.flatMap((r) => (r.type === "item" ? [r.candidate] : []));
    const h = hiddenTicked(cands, onScreen, scan.selection);
    return { count: h.length, bytes: h.reduce((s, c) => s + (c.size ?? 0), 0) };
  }, [cands, rows, scan.selection]);
  const kinds = useMemo(() => kindsPresent(cands), [cands]);
  // A different scan's results drop Ticked-only (its snapshot is of the old
  // scan). Only once that scan settles: a refused Rescan puts the old one back.
  const settled = scan.scanning ? null : (scan.result?.scanId ?? null);
  const lastSettled = useRef(settled);
  useEffect(() => {
    if (settled === null || settled === lastSettled.current) return;
    if (lastSettled.current !== null) setOnly(null);
    lastSettled.current = settled;
  }, [settled]);
  const setClosed = (next: ReadonlySet<string>) => setCollapsed((c) => ({ ...c, [groupBy]: next }));
  const openAll = () => setClosed(new Set());
  function changeQuery(q: string) {
    // A changed search opens every group, so no match sits in a closed one.
    if (q.trim() && q.trim() !== query.trim()) openAll();
    setQuery(q);
  }
  function changeKind(k: KindFilter) {
    if (k !== kind) openAll();
    setKind(k);
  }
  function clearFilters() {
    setQuery("");
    setKind("all");
    setOnly(null);
  }
  function changeTickedOnly(on: boolean) {
    if (on) openAll();
    setOnly(on ? new Set(scan.selection) : null);
  }
  const t = useMemo(() => totals(cands, scan.selection), [cands, scan.selection]);
  // The backend refuses the whole clean if any id is ineligible.
  const selected = useMemo(() => cands.filter((c) => c.eligible && scan.selection.has(c.id)), [cands, scan.selection]);
  const closeMenu = useCallback(() => setMenu(null), []);
  // A second confirm while a clean runs is ignored.
  const reclaiming = useRef(false);
  // A clean that was already running when this page loaded (a reload
  // mid-clean): shown from its events, until `clean-done`.
  const attached = useRef(false);
  const reload = useRef(scan.reload);
  reload.current = scan.reload;
  const cleanedCb = useRef(onCleaned);
  cleanedCb.current = onCleaned;

  useEffect(() => {
    let disposed = false;
    const offs = [
      events.onCleanProgress(() => {
        if (attached.current) setCleaning((p) => p && { ...p, done: p.done + 1 });
      }),
      events.onCleanDone(() => ended()),
    ];
    // The attached clean ended: drop its state, show the updated results.
    function ended() {
      if (!attached.current) return;
      attached.current = false;
      setCleaning(null);
      setStopping(false);
      cleanedCb.current?.();
      void reload.current().catch((e) => setError(String(e)));
    }
    // Listening first: a clean ending from here on is seen.
    void Promise.all(offs)
      .then(() => api.scanStatus())
      .then(
        (st) => {
          if (disposed || st.busy !== "cleaning" || reclaiming.current) return;
          attached.current = true;
          setCleaning({ done: st.cleanDone, total: st.cleanTotal });
          // Its clean-done may have been handled before this reply: ask again.
          return api.scanStatus().then((again) => {
            if (!disposed && again.busy !== "cleaning") ended();
          });
        },
        () => {},
      )
      .catch(() => {});
    return () => {
      disposed = true;
      offs.forEach((p) => void p.then((off) => off()));
    };
  }, []);

  // Re-read settings so the dialog shows the mode that will actually run.
  async function openConfirm() {
    if (!scan.result) return;
    setError(null);
    let s: Settings;
    try {
      s = await api.getSettings();
    } catch (e) {
      setError(String(e));
      return;
    }
    setSettings(s);
    setConfirming({ scanId: scan.result.scanId, items: selected, dryRun: s.dryRun, recycle: s.recycle });
  }

  async function reclaim(c: Confirming) {
    if (reclaiming.current) return;
    reclaiming.current = true;
    setConfirming(null);
    setSummary(null);
    setError(null);
    setCleaning({ done: 0, total: c.items.length });
    let off: (() => void) | null = null;
    try {
      off = await events.onCleanProgress(() => setCleaning((p) => p && { ...p, done: p.done + 1 }));
      const { results, notes } = await api.clean(
        c.scanId,
        c.items.map((x) => x.id),
        c.dryRun,
        c.recycle,
      );
      setSummary({ results, dryRun: c.dryRun, notes, items: c.items });
      await scan.reload();
    } catch (e) {
      setError(String(e));
    } finally {
      off?.();
      setCleaning(null);
      setStopping(false);
      reclaiming.current = false;
      // Even a refused or failed clean may have removed items already.
      cleanedCb.current?.();
    }
  }

  async function stopClean() {
    setStopping(true);
    try {
      await api.cleanCancel();
    } catch (e) {
      setError(String(e));
    }
  }

  async function neverSweep(c: Candidate) {
    setMenu(null);
    try {
      const s = await api.getSettings();
      if (!s.pathExclusions.some((p) => samePath(p, c.path))) {
        await api.setSettings({ ...s, pathExclusions: [...s.pathExclusions, c.path] });
      }
    } catch (e) {
      setError(String(e));
      return;
    }
    scan.markExcluded(c.id);
  }

  const busy = scan.scanning || cleaning !== null;
  // For the sidebar (reclaimable size) and Settings (Save waits while busy).
  const statusCb = useRef(onStatus);
  statusCb.current = onStatus;
  useEffect(() => statusCb.current?.({ reclaimable: t.reclaimable, busy }), [t.reclaimable, busy]);

  // Settings saved on their page: use them, and show the results with the new exclusions.
  const firstRev = useRef(settingsRev);
  useEffect(() => {
    if (settingsRev === firstRev.current) return;
    void api.getSettings().then(setSettings, (e) => setError(String(e)));
    void reload.current().catch((e) => setError(String(e)));
  }, [settingsRev]);

  // "Rescan now" from the tray: the page's own Rescan (with the saved
  // settings), unless something is in the way (the confirm dialog open, a
  // scan or clean running).
  const rescanFromTray = useRef<() => void>(() => {});
  rescanFromTray.current = () => {
    if (busy || confirming) return;
    setError(null);
    void scan.start().catch((e) => setError(String(e)));
  };
  useEffect(() => {
    const off = events.onRescanRequested(() => rescanFromTray.current());
    return () => void off.then((f) => f());
  }, []);
  const problems = summary?.results.filter((r) => !["freed", "dryRun", "recycled"].includes(r.outcome.status)) ?? [];
  const dryRunNotes = summary?.results.filter((r) => r.outcome.status === "dryRun" && r.outcome.note) ?? [];
  const itemLabel = (id: string) => {
    const item = summary?.items.find((c) => c.id === id);
    return item ? (item.kind === "projectFolder" ? item.path : item.folder) : id;
  };
  const shownError = error ?? scan.error;

  const mode = settings?.dryRun
    ? "Dry run: nothing will be deleted"
    : settings?.recycle
      ? "Recycle Bin mode: what Sweep deletes can be restored"
      : null;

  return (
    <div className="clean-page">
      <Hero
        reclaimable={t.reclaimable}
        selected={t.selected}
        ticked={selected.length}
        count={t.count}
        noun={noun(cands, t.count)}
        mode={mode}
        unsaved={settingsDirty}
      >
        {scan.scanning ? (
          <button onClick={() => void scan.cancel()}>Cancel scan</button>
        ) : (
          <button
            disabled={busy}
            onClick={() => {
              setError(null);
              void scan.start().catch((e) => setError(String(e)));
            }}
          >
            <Icon name="refresh" size={14} /> Rescan
          </button>
        )}
        {cleaning && (
          <button disabled={stopping} onClick={() => void stopClean()}>
            {stopping ? "Stopping…" : "Stop after current items"}
          </button>
        )}
        <button className="primary big" disabled={busy || selected.length === 0} onClick={() => void openConfirm()}>
          {cleaning ? `Cleaning ${cleaning.done}/${cleaning.total}…` : `Reclaim ${humanSize(t.selected)}`}
        </button>
      </Hero>

      <KindBar cands={cands} />

      <FindBar
        query={query}
        onQuery={changeQuery}
        kind={kind}
        onKind={changeKind}
        kinds={kinds}
        tickedOnly={only !== null}
        onTickedOnly={changeTickedOnly}
        groupBy={groupBy}
        onGroupBy={setGroupBy}
        sort={sort}
        onSort={setSort}
        onExpandAll={openAll}
        onCollapseAll={() => setClosed(new Set(groups.map((g) => g.key)))}
        hidden={hidden}
        onShowAll={clearFilters}
      />

      {shownError && (
        <div className="status-line error" role="alert">
          {shownError}
        </div>
      )}
      {summary && (
        <div className={`status-line${problems.length ? " warn" : " ok"}`} role="status">
          <span>{cleanSummary(summary.results, summary.dryRun, summary.items)}</span>
          {summary.notes.map((n) => (
            <span key={n}>{n}</span>
          ))}
          {dryRunNotes.map((r) => (
            <span key={r.id}>
              {itemLabel(r.id)}: {"note" in r.outcome ? r.outcome.note : ""}
            </span>
          ))}
          {problems.map((r) => {
            const item = summary.items.find((c) => c.id === r.id);
            return (
              <span key={r.id} title={item?.path ?? r.id}>
                {itemLabel(r.id)}: {r.outcome.status}: {"reason" in r.outcome ? r.outcome.reason : ""}
              </span>
            );
          })}
        </div>
      )}

      {filtering && cands.length > 0 && shown.length === 0 ? (
        <div className="empty">
          No items match. <button onClick={clearFilters}>Clear filters</button>
        </div>
      ) : (
        <CandidateList
          rows={rows}
          groupBy={groupBy}
          collapsed={closed}
          filtered={filtering}
          onToggleOpen={(k) => {
            const next = new Set(closed);
            if (!next.delete(k)) next.add(k);
            setClosed(next);
          }}
          selection={scan.selection}
          now={now}
          onToggle={scan.toggle}
          onToggleGroup={scan.setGroup}
          onContextMenu={(c, x, y) => {
            // Docker rows have no folder to reveal or exclude.
            if (c.kind !== "docker") setMenu({ c, x, y });
          }}
        />
      )}

      <div className="footer">
        <span>
          {scan.scanning
            ? `Scanning… ${cands.length} found`
            : scan.result?.finishedAt
              ? `Scanned ${timeAgo(scan.result.finishedAt, now)}`
              : ""}
          {settings && settings.roots.length > 0 && ` · ${settings.roots.join(", ")}`}
        </span>
        {!!scan.result?.skippedDirs && <span>{scan.result.skippedDirs} folders couldn't be read</span>}
      </div>

      {confirming && (
        <ConfirmDialog
          items={confirming.items}
          dryRun={confirming.dryRun}
          recycle={confirming.recycle}
          onConfirm={() => void reclaim(confirming)}
          onCancel={() => setConfirming(null)}
        />
      )}
      {menu && (
        <ContextMenu
          {...menu}
          onReveal={(c) => {
            setMenu(null);
            void api.reveal(c.path).catch((e) => setError(String(e)));
          }}
          neverDisabled={cleaning !== null}
          onNever={(c) => {
            if (cleaning === null) void neverSweep(c);
          }}
          onClose={closeMenu}
        />
      )}
    </div>
  );
}
