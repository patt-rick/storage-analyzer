import type { HistoryEntry } from "../api";

/** One clean, as the history log recorded it. */
export interface Run {
  key: string;
  /** When its last item finished (seconds). */
  at: number;
  dryRun: boolean;
  /** Newest first. */
  items: HistoryEntry[];
  /** Space actually freed (freed, plus the freed part of partial ones). */
  freed: number;
  /** Moved to the Recycle Bin: freed only once the bin is emptied. */
  binned: number;
  /** A dry run's "would free". */
  wouldFree: number;
  failed: number;
  skipped: number;
  /** Items only partly cleaned (partial, partly recycled). */
  partial: number;
  /** Items the clean reached (those "Stopped by you" before starting are not). */
  count: number;
  /** Left when the user stopped the clean. */
  notStarted: number;
}

/** The reason the backend gives items a stopped clean never started (clean.rs `STOPPED`). */
export const STOPPED = "Stopped by you";

/** Entries without a run id (logged before 1.0) more than this far apart are different cleans. */
const LEGACY_GAP_SECS = 120;

/** Groups the log (newest first) into cleans, newest first. */
export function groupRuns(entries: HistoryEntry[]): Run[] {
  const runs: Run[] = [];
  const byId = new Map<string, Run>();
  let legacy: Run | null = null;
  let legacyOldest = 0;
  for (const entry of entries) {
    let run: Run | undefined;
    if (entry.run) {
      legacy = null;
      run = byId.get(entry.run);
      if (!run) {
        run = blank(entry.run, entry);
        byId.set(entry.run, run);
        runs.push(run);
      }
    } else {
      if (!legacy || legacy.dryRun !== entry.dryRun || legacyOldest - entry.at > LEGACY_GAP_SECS) {
        legacy = blank(`t${entry.at}-${runs.length}`, entry);
        runs.push(legacy);
      }
      legacyOldest = entry.at;
      run = legacy;
    }
    add(run, entry);
  }
  return runs;
}

function blank(key: string, first: HistoryEntry): Run {
  return {
    key,
    at: first.at,
    dryRun: first.dryRun,
    items: [],
    freed: 0,
    binned: 0,
    wouldFree: 0,
    failed: 0,
    skipped: 0,
    partial: 0,
    count: 0,
    notStarted: 0,
  };
}

function add(r: Run, e: HistoryEntry) {
  r.items.push(e);
  r.at = Math.max(r.at, e.at);
  const o = e.outcome;
  switch (o.status) {
    case "freed":
      r.freed += o.bytes;
      break;
    case "partial":
      r.freed += o.freed;
      r.partial++;
      break;
    case "recycled":
      r.binned += o.bytes;
      break;
    case "partlyRecycled":
      r.binned += o.bytes;
      r.partial++;
      break;
    case "dryRun":
      r.wouldFree += o.bytes;
      break;
    case "failed":
      r.failed++;
      break;
    case "skipped":
      if (o.reason === STOPPED) {
        r.notStarted++;
        return;
      }
      r.skipped++;
      break;
  }
  r.count++;
}

/** Real cleans only: dry runs free nothing. */
export function historyTotals(runs: Run[]) {
  const real = runs.filter((r) => !r.dryRun);
  return {
    freed: real.reduce((s, r) => s + r.freed, 0),
    binned: real.reduce((s, r) => s + r.binned, 0),
    cleans: real.length,
    last: real[0] ?? null,
  };
}
