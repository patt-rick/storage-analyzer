import { useCallback, useEffect, useMemo, useState } from "react";
import { api, events, type Candidate, type CleanItemResult, type Settings } from "../api";
import { humanSize, timeAgo } from "../format";
import { CandidateList } from "./CandidateList";
import { ConfirmDialog } from "./ConfirmDialog";
import { ContextMenu } from "./ContextMenu";
import { flatten, groupCandidates, totals, type GroupBy } from "./grouping";
import { SettingsPanel } from "./SettingsPanel";
import { SummaryBar } from "./SummaryBar";
import { useScan } from "./useScan";

function freedOf(r: CleanItemResult): number {
  const o = r.outcome;
  if (o.status === "freed" || o.status === "dryRun") return o.bytes;
  if (o.status === "partial") return o.freed;
  return 0;
}

/** What the user saw in the confirm dialog: exactly this is cleaned, in this mode. */
interface Confirming {
  scanId: string;
  items: Candidate[];
  dryRun: boolean;
}

export function CleanView() {
  const scan = useScan();
  const [groupBy, setGroupBy] = useState<GroupBy>("project");
  const [settings, setSettings] = useState<Settings | null>(null);
  const [confirming, setConfirming] = useState<Confirming | null>(null);
  const [cleaning, setCleaning] = useState<{ done: number; total: number } | null>(null);
  const [summary, setSummary] = useState<CleanItemResult[] | null>(null);
  const [menu, setMenu] = useState<{ c: Candidate; x: number; y: number } | null>(null);
  const [showSettings, setShowSettings] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    void api.getSettings().then(setSettings, (e) => setError(String(e)));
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
    setConfirming(null);
    setSummary(null);
    setError(null);
    setCleaning({ done: 0, total: c.items.length });
    let off: (() => void) | null = null;
    try {
      off = await events.onCleanProgress(() => setCleaning((p) => p && { ...p, done: p.done + 1 }));
      setSummary(
        await api.clean(
          c.scanId,
          c.items.map((x) => x.id),
          c.dryRun,
        ),
      );
      await scan.reload();
    } catch (e) {
      setError(String(e));
    } finally {
      off?.();
      setCleaning(null);
    }
  }

  async function neverSweep(c: Candidate) {
    setMenu(null);
    try {
      const s = await api.getSettings();
      await api.setSettings({ ...s, pathExclusions: [...s.pathExclusions, c.path] });
    } catch (e) {
      setError(String(e));
      return;
    }
    scan.markExcluded(c.id);
  }

  const busy = scan.scanning || cleaning !== null;
  const freed = summary?.reduce((s, r) => s + freedOf(r), 0) ?? 0;
  const problems = summary?.filter((r) => r.outcome.status !== "freed" && r.outcome.status !== "dryRun") ?? [];
  const wasDryRun = !!summary?.some((r) => r.outcome.status === "dryRun");
  const shownError = error ?? scan.error;

  return (
    <>
      <SummaryBar reclaimable={t.reclaimable} selected={t.selected} count={t.count}>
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
        </div>
      )}
      {summary && (
        <div className="toolbar">
          {wasDryRun ? "Dry run: would free" : "Freed"} {humanSize(freed)} from {summary.length - problems.length}{" "}
          folders.
          {problems.map((r) => (
            <span key={r.id} title={r.id}>
              {r.outcome.status}: {"reason" in r.outcome ? r.outcome.reason : ""}
            </span>
          ))}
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
          onClose={(saved) => {
            setShowSettings(false);
            if (saved) setSettings(saved);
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
          onNever={(c) => void neverSweep(c)}
          onClose={closeMenu}
        />
      )}
    </>
  );
}
