import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, events, type Candidate, type CleanItemResult, type Settings } from "../api";
import { humanSize, timeAgo } from "../format";
import { CandidateList } from "./CandidateList";
import { ConfirmDialog } from "./ConfirmDialog";
import { ContextMenu } from "./ContextMenu";
import { flatten, groupCandidates, noun, totals, type GroupBy } from "./grouping";
import { SettingsPanel } from "./SettingsPanel";
import { SummaryBar } from "./SummaryBar";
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
  const dryRun = count("dryRun") > 0 ? true : count("freed", "partial", "failed") > 0 ? false : confirmedDryRun;
  const bytes = humanSize(results.reduce((s, r) => s + freedOf(r), 0));
  const done = count("freed", "dryRun");
  const partial = count("partial");
  const failed = count("failed");
  const skipped = count("skipped");
  const head = dryRun
    ? done + partial
      ? `Dry run: would free ${bytes} from ${folders(done + partial)}`
      : "Dry run: nothing would be freed"
    : done + partial
      ? `Freed ${bytes} from ${folders(done + partial)}`
      : "Nothing was freed";
  const tail = [
    partial && `${partial} partly freed`,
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
}

/** Shown when closing is refused mid-clean; cleared when the clean ends. */
const CLOSE_BLOCKED = "Cleaning — wait for it to finish before closing Sweep.";
/** Drop the close-blocked message, keeping any other error. */
const withoutCloseBlocked = (e: string | null) => (e === CLOSE_BLOCKED ? null : e);

export function CleanView() {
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
  const [showSettings, setShowSettings] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Closing was refused mid-clean: offer to stop after the running items and close.
  const [closeOffer, setCloseOffer] = useState(false);
  const [stopping, setStopping] = useState(false);

  useEffect(() => {
    void api.getSettings().then(setSettings, (e) => setError(String(e)));
  }, []);

  // The backend keeps the window open while a clean runs; say why.
  useEffect(() => {
    const off = events.onCloseBlocked(() => {
      setError(CLOSE_BLOCKED);
      setCloseOffer(true);
    });
    return () => void off.then((f) => f());
  }, []);

  const now = Math.floor(Date.now() / 1000);
  const cands = scan.result?.candidates ?? [];
  const rows = useMemo(() => flatten(groupCandidates(cands, groupBy)), [cands, groupBy]);
  const t = useMemo(() => totals(cands, scan.selection), [cands, scan.selection]);
  // The backend refuses the whole clean if any id is ineligible.
  const selected = useMemo(
    () => cands.filter((c) => c.eligible && scan.selection.has(c.id)),
    [cands, scan.selection],
  );
  const closeMenu = useCallback(() => setMenu(null), []);
  // A second confirm while a clean runs is ignored.
  const reclaiming = useRef(false);
  // A clean that was already running when this page loaded (a reload
  // mid-clean): shown from its events, until `clean-done`.
  const attached = useRef(false);
  const reload = useRef(scan.reload);
  reload.current = scan.reload;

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
      setCloseOffer(false);
      setError(withoutCloseBlocked);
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
    setConfirming({ scanId: scan.result.scanId, items: selected, dryRun: s.dryRun });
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
      );
      setSummary({ results, dryRun: c.dryRun, notes, items: c.items });
      await scan.reload();
    } catch (e) {
      setError(String(e));
    } finally {
      off?.();
      setCleaning(null);
      setStopping(false);
      setCloseOffer(false);
      setError(withoutCloseBlocked);
      reclaiming.current = false;
    }
  }

  async function stopClean(close: boolean) {
    setStopping(true);
    if (close) {
      setCloseOffer(false);
      setError("Stopping after the current items; Sweep closes when they finish.");
    }
    try {
      await api.cleanCancel(close);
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
  const problems =
    summary?.results.filter((r) => r.outcome.status !== "freed" && r.outcome.status !== "dryRun") ?? [];
  const dryRunNotes = summary?.results.filter((r) => r.outcome.status === "dryRun" && r.outcome.note) ?? [];
  const itemLabel = (id: string) => {
    const item = summary?.items.find((c) => c.id === id);
    return item ? (item.kind === "cache" ? item.folder : item.path) : id;
  };
  const shownError = error ?? scan.error;

  return (
    <>
      <SummaryBar reclaimable={t.reclaimable} selected={t.selected} count={t.count} noun={noun(cands, t.count)}>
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
            Rescan
          </button>
        )}
        {cleaning && (
          <button disabled={stopping} onClick={() => void stopClean(false)}>
            {stopping ? "Stopping…" : "Stop after current items"}
          </button>
        )}
        <button disabled={busy} onClick={() => setShowSettings(true)}>
          Settings
        </button>
        <button className="primary" disabled={busy || selected.length === 0} onClick={() => void openConfirm()}>
          {cleaning ? `Cleaning ${cleaning.done}/${cleaning.total}…` : `Reclaim ${humanSize(t.selected)}`}
        </button>
      </SummaryBar>

      <div className="toolbar">
        Group by
        <button className={groupBy === "project" ? "active" : ""} onClick={() => setGroupBy("project")}>
          Project
        </button>
        <button className={groupBy === "kind" ? "active" : ""} onClick={() => setGroupBy("kind")}>
          Kind
        </button>
        {settings?.dryRun && <span>Dry run is on: nothing will be deleted</span>}
      </div>

      {shownError && (
        <div className="error" role="alert">
          {shownError}
          {closeOffer && (
            <button onClick={() => void stopClean(true)}>Stop after current items and close</button>
          )}
        </div>
      )}
      {summary && (
        <div className="toolbar" role="status">
          {cleanSummary(summary.results, summary.dryRun, summary.items)}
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

      <CandidateList
        rows={rows}
        groupBy={groupBy}
        selection={scan.selection}
        now={now}
        onToggle={scan.toggle}
        onToggleGroup={scan.setGroup}
        onContextMenu={(c, x, y) => setMenu({ c, x, y })}
      />

      <div className="footer">
        <span>
          {scan.scanning
            ? `Scanning… ${cands.length} found`
            : scan.result?.finishedAt
              ? `Scanned ${timeAgo(scan.result.finishedAt, now)}`
              : ""}
        </span>
        {!!scan.result?.skippedDirs && <span>{scan.result.skippedDirs} folders couldn't be read</span>}
      </div>

      {confirming && (
        <ConfirmDialog
          items={confirming.items}
          dryRun={confirming.dryRun}
          onConfirm={() => void reclaim(confirming)}
          onCancel={() => setConfirming(null)}
        />
      )}
      {showSettings && (
        <SettingsPanel
          busy={cleaning !== null}
          onClose={(saved) => {
            setShowSettings(false);
            if (!saved) return;
            setSettings(saved);
            // New exclusions apply to the rows on screen right away.
            void scan.reload().catch((e) => setError(String(e)));
          }}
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
    </>
  );
}
