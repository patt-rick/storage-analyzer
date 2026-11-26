import type { HistoryEntry } from "../api";
import { groupRuns, historyTotals } from "./runs";

const e = (at: number, outcome: HistoryEntry["outcome"], over: Partial<HistoryEntry> = {}): HistoryEntry => ({
  at,
  path: `C:\\p${at}`,
  outcome,
  dryRun: false,
  ...over,
});

test("entries with the same run id form one clean, newest clean first", () => {
  const runs = groupRuns([
    e(300, { status: "freed", bytes: 5 }, { run: "b" }),
    e(200, { status: "freed", bytes: 1 }, { run: "a" }),
    e(100, { status: "freed", bytes: 2 }, { run: "a" }),
  ]);
  expect(runs.map((r) => [r.key, r.items.length, r.freed])).toEqual([
    ["b", 1, 5],
    ["a", 2, 3],
  ]);
  expect(runs[1].at).toBe(200);
});

test("old entries without a run id are grouped by time and by mode", () => {
  const runs = groupRuns([
    e(1000, { status: "freed", bytes: 1 }),
    e(990, { status: "freed", bytes: 1 }),
    e(500, { status: "freed", bytes: 1 }), // 490 s earlier: another clean
    e(490, { status: "dryRun", bytes: 7 }, { dryRun: true }), // mode changed
  ]);
  expect(runs.map((r) => r.items.length)).toEqual([2, 1, 1]);
  expect(runs[2].dryRun).toBe(true);
  expect(runs[2].wouldFree).toBe(7);
});

test("a run id never merges with neighbouring legacy entries", () => {
  const runs = groupRuns([e(105, { status: "freed", bytes: 1 }, { run: "x" }), e(100, { status: "freed", bytes: 1 })]);
  expect(runs).toHaveLength(2);
});

test("partial frees count as freed; the bin and failures are counted apart", () => {
  const [r] = groupRuns([
    e(5, { status: "partial", freed: 4, reason: "in use" }, { run: "r" }),
    e(4, { status: "recycled", bytes: 10 }, { run: "r" }),
    e(3, { status: "partlyRecycled", bytes: 6, reason: "x" }, { run: "r" }),
    e(2, { status: "failed", reason: "denied" }, { run: "r" }),
    e(1, { status: "skipped", reason: "running" }, { run: "r" }),
  ]);
  expect(r).toMatchObject({ freed: 4, binned: 16, failed: 1, skipped: 1, partial: 2 });
});

test("items a stopped clean never started are not counted as its items", () => {
  const [r] = groupRuns([
    e(3, { status: "skipped", reason: "Stopped by you" }, { run: "s" }),
    e(2, { status: "skipped", reason: "Docker isn't running" }, { run: "s" }),
    e(1, { status: "freed", bytes: 1 }, { run: "s" }),
  ]);
  expect(r).toMatchObject({ count: 2, notStarted: 1, skipped: 1 });
});

test("totals leave dry runs out", () => {
  const runs = groupRuns([
    e(300, { status: "dryRun", bytes: 99 }, { run: "d", dryRun: true }),
    e(200, { status: "freed", bytes: 3 }, { run: "a" }),
    e(100, { status: "recycled", bytes: 4 }, { run: "b" }),
  ]);
  expect(historyTotals(runs)).toEqual({ freed: 3, binned: 4, cleans: 2, last: runs[1] });
  expect(historyTotals([])).toEqual({ freed: 0, binned: 0, cleans: 0, last: null });
});
