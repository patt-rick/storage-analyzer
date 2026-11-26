import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, type CleanOutcome, type HistoryPage as Log } from "../api";
import { Icon } from "../components/icons";
import { humanSize, timeAgo } from "../format";
import { groupRuns, historyTotals, STOPPED, type Run } from "./runs";

const capitalise = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** Items listed per opened clean; the rest are counted. */
const SHOWN_ITEMS = 50;

const clock = (at: number) =>
  new Date(at * 1000).toLocaleString(undefined, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });

function mode(r: Run): string {
  if (r.dryRun) return "dry run";
  if (r.freed + r.binned === 0 && r.partial === 0) return "nothing removed";
  const binned = r.items.some((e) => e.outcome.status === "recycled" || e.outcome.status === "partlyRecycled");
  const deleted = r.items.some((e) => e.outcome.status === "freed" || e.outcome.status === "partial");
  return binned && deleted ? "deleted and Recycle Bin" : binned ? "Recycle Bin" : "deleted";
}

function outcomeText(o: CleanOutcome): { text: string; warn?: boolean } {
  switch (o.status) {
    case "freed":
      return { text: `${humanSize(o.bytes)} · freed` };
    case "recycled":
      return { text: `${humanSize(o.bytes)} · in the Recycle Bin` };
    case "partlyRecycled":
      return { text: `${humanSize(o.bytes)} to the Recycle Bin · ${o.reason}`, warn: true };
    case "partial":
      return { text: `${humanSize(o.freed)} freed · ${o.reason}`, warn: true };
    case "failed":
      return { text: `failed: ${o.reason}`, warn: true };
    case "skipped":
      return { text: o.reason === STOPPED ? "not started (stopped)" : `skipped: ${o.reason}` };
    case "dryRun":
      return { text: `would free ${humanSize(o.bytes)}${o.note ? ` · ${o.note}` : ""}` };
  }
}

/**
 * Every clean Sweep made, newest first, and what they freed. `active`: the
 * page is on screen (it re-reads then); `rev` changes after every clean.
 */
export function HistoryPage({
  active,
  rev,
  onFreed,
}: {
  active: boolean;
  rev: number;
  /** The total freed, for the sidebar. */
  onFreed?: (bytes: number) => void;
}) {
  const [log, setLog] = useState<Log | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());
  const reqId = useRef(0);
  const freedCb = useRef(onFreed);
  freedCb.current = onFreed;

  const load = useCallback(() => {
    const id = ++reqId.current;
    void api.getHistory().then(
      (l) => {
        if (id !== reqId.current) return; // a newer read won
        setLog(l);
        setError(null);
        freedCb.current?.(l.freed);
      },
      (e) => id === reqId.current && setError(String(e)),
    );
  }, []);

  // On mount and after every clean (the sidebar shows the total), and whenever the page is shown.
  useEffect(load, [rev, load]);
  const shownBefore = useRef(active);
  useEffect(() => {
    if (active && !shownBefore.current) load();
    shownBefore.current = active;
  }, [active, load]);

  // When older lines were left out, the oldest clean listed may be cut short: it isn't listed.
  const runs = useMemo(() => {
    const all = groupRuns(log?.entries ?? []);
    return log?.truncated ? all.slice(0, -1) : all;
  }, [log]);
  const t = useMemo(() => historyTotals(runs), [runs]);
  const now = Math.floor(Date.now() / 1000);

  const toggle = (key: string) =>
    setOpen((s) => {
      const next = new Set(s);
      if (!next.delete(key)) next.add(key);
      return next;
    });

  return (
    <div className="history">
      <div className="stats">
        <div className="stat">
          <div className="muted">Freed so far</div>
          <div className="stat-value accent" data-testid="freed-total">
            {humanSize(log?.freed ?? 0)}
          </div>
          <div className="muted small">
            {t.cleans === 0
              ? "No cleans yet"
              : `${t.cleans}${log?.truncated ? "+" : ""} ${t.cleans === 1 ? "clean" : "cleans"}`}
          </div>
        </div>
        <div className="stat">
          <div className="muted">Moved to the Recycle Bin</div>
          <div className="stat-value">{humanSize(log?.binned ?? 0)}</div>
          <div className="muted small">Freed once the bin is emptied</div>
        </div>
        <div className="stat">
          <div className="muted">Last clean</div>
          <div className="stat-value">{t.last ? capitalise(timeAgo(t.last.at, now)) : "—"}</div>
          <div className="muted small">
            {t.last ? `${clock(t.last.at)} · ${t.last.count} ${t.last.count === 1 ? "item" : "items"}` : ""}
          </div>
        </div>
      </div>

      {error && (
        <div className="error" role="alert">
          Couldn't read the history: {error}{" "}
          <button className="link" onClick={load}>
            Retry
          </button>
        </div>
      )}
      {!!log?.skipped && (
        <div className="muted small">
          {log.skipped} {log.skipped === 1 ? "line" : "lines"} of the log couldn't be read.
        </div>
      )}

      <h2 className="sec">Cleans</h2>
      {log?.truncated && (
        <p className="muted small truncated">Older cleans aren't listed. The totals above include them.</p>
      )}
      {log && runs.length === 0 && <p className="empty">No cleans yet. What Sweep removes shows up here.</p>}
      <ul className="runs">
        {runs.map((r) => {
          const isOpen = open.has(r.key);
          const shown = r.items.filter((e) => !(e.outcome.status === "skipped" && e.outcome.reason === STOPPED));
          return (
            <li key={r.key}>
              <button className="run-row" aria-expanded={isOpen} onClick={() => toggle(r.key)}>
                <span className={`chev${isOpen ? " open" : ""}`}>
                  <Icon name="chevron" size={14} />
                </span>
                <span className="run-when">{clock(r.at)}</span>
                <span className="run-what muted">
                  {r.count} {r.count === 1 ? "item" : "items"} ·{" "}
                  <span className={r.dryRun ? "dry" : ""}>{mode(r)}</span>
                  {r.notStarted > 0 && ` · ${r.notStarted} not started`}
                </span>
                <span className="run-warn">{r.failed > 0 ? `${r.failed} failed` : ""}</span>
                <span className="run-size">
                  {r.dryRun ? (
                    <span className="muted">would free {humanSize(r.wouldFree)}</span>
                  ) : (
                    humanSize(r.freed + r.binned)
                  )}
                </span>
              </button>
              {isOpen && (
                <ul className="run-items">
                  {shown.slice(0, SHOWN_ITEMS).map((e, i) => {
                    const o = outcomeText(e.outcome);
                    return (
                      <li key={i}>
                        <span className="muted path" title={e.path}>
                          {e.path}
                        </span>
                        <span className={o.warn ? "warn" : ""}>{o.text}</span>
                      </li>
                    );
                  })}
                  {shown.length > SHOWN_ITEMS && (
                    <li className="muted">and {(shown.length - SHOWN_ITEMS).toLocaleString()} more</li>
                  )}
                </ul>
              )}
            </li>
          );
        })}
      </ul>
    </div>
  );
}
