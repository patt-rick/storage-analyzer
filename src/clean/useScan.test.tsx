import { act, renderHook, waitFor } from "@testing-library/react";
import type { CandidateFound, ScanDone, ScanResult } from "../api";
import { cacheCand, cand } from "./testData";
import { useScan } from "./useScan";

const h = vi.hoisted(() => ({
  found: null as null | ((e: CandidateFound) => void),
  done: null as null | ((e: ScanDone) => void),
  api: {
    getResults: vi.fn(),
    scanStart: vi.fn(),
    scanCancel: vi.fn(),
    scanStatus: vi.fn(),
    clean: vi.fn(),
    getSettings: vi.fn(),
    setSettings: vi.fn(),
    reveal: vi.fn(),
    listDrives: vi.fn(),
  },
}));

vi.mock("../api", () => ({
  api: h.api,
  events: {
    onFound: (cb: (e: CandidateFound) => void) => {
      h.found = cb;
      return Promise.resolve(() => {});
    },
    onSized: () => Promise.resolve(() => {}),
    onDone: (cb: (e: ScanDone) => void) => {
      h.done = cb;
      return Promise.resolve(() => {});
    },
    onCleanProgress: () => Promise.resolve(() => {}),
  },
}));

const fresh = (over: Partial<ScanResult> = {}): ScanResult => ({
  scanId: "old",
  startedAt: 0,
  finishedAt: Math.floor(Date.now() / 1000),
  candidates: [],
  skippedDirs: 0,
  cancelled: false,
  ...over,
});

beforeEach(() => {
  vi.clearAllMocks();
  h.api.getResults.mockResolvedValue(fresh());
  h.api.scanStart.mockResolvedValue(undefined);
  h.api.scanStatus.mockResolvedValue(idle);
});

const idle = { busy: "idle", scanId: null, cleanDone: 0, cleanTotal: 0 };
const scanning = (scanId: string) => ({ busy: "scanning", scanId, cleanDone: 0, cleanTotal: 0 });

test("reloading mid-scan attaches to the running scan instead of starting one", async () => {
  // Stale results would start a scan; the backend is already scanning.
  h.api.getResults.mockResolvedValue(fresh({ finishedAt: 1 }));
  h.api.scanStatus.mockResolvedValue(scanning("run1"));
  const hook = renderHook(() => useScan());
  await waitFor(() => expect(hook.result.current.result?.scanId).toBe("run1"));
  expect(hook.result.current.scanning).toBe(true);
  expect(hook.result.current.error).toBeNull();
  expect(h.api.scanStart).not.toHaveBeenCalled();

  act(() => h.found!({ scanId: "run1", candidate: cand({ id: "a", preTicked: true }) }));
  await waitFor(() => expect(hook.result.current.result!.candidates).toHaveLength(1));

  h.api.getResults.mockResolvedValue(fresh({ scanId: "run1", candidates: [cand({ id: "a" }), cand({ id: "b" })] }));
  act(() => h.done!({ scanId: "run1", skippedDirs: 0, cancelled: false }));
  await waitFor(() => expect(hook.result.current.result!.candidates).toHaveLength(2));
  expect(hook.result.current.scanning).toBe(false);
  expect(h.api.scanStart).not.toHaveBeenCalled();
});

test("a scan that ends while the UI attaches is not waited on forever", async () => {
  // Its scan-done went out before this page listened.
  h.api.scanStatus.mockResolvedValueOnce(scanning("run1")).mockResolvedValue(idle);
  const hook = renderHook(() => useScan());
  h.api.getResults.mockResolvedValue(fresh({ scanId: "run1", candidates: [cand({ id: "a" })] }));
  await waitFor(() => expect(hook.result.current.result?.candidates).toHaveLength(1));
  expect(hook.result.current.scanning).toBe(false);
  expect(h.api.scanStart).not.toHaveBeenCalled();
});

test("reloading mid-clean shows the results and starts no scan", async () => {
  h.api.getResults.mockResolvedValue(fresh({ finishedAt: 1, candidates: [cand({ id: "a" })] }));
  h.api.scanStatus.mockResolvedValue({ busy: "cleaning", scanId: null, cleanDone: 1, cleanTotal: 3 });
  const hook = renderHook(() => useScan());
  await waitFor(() => expect(hook.result.current.result?.candidates).toHaveLength(1));
  await new Promise((r) => setTimeout(r, 50));
  expect(h.api.scanStart).not.toHaveBeenCalled();
  expect(hook.result.current.error).toBeNull();
});

async function startScan() {
  const hook = renderHook(() => useScan());
  await waitFor(() => expect(hook.result.current.result?.scanId).toBe("old"));
  await act(() => hook.result.current.start());
  const id = hook.result.current.result!.scanId;
  return { hook, id };
}

test("a repeated candidate-found is shown once and does not re-tick", async () => {
  const { hook, id } = await startScan();
  const a = cand({ id: "a", preTicked: true });
  act(() => {
    h.found!({ scanId: id, candidate: a });
    h.found!({ scanId: id, candidate: a });
  });
  await waitFor(() => expect(hook.result.current.result!.candidates).toHaveLength(1));
  expect(hook.result.current.selection.has("a")).toBe(true);

  act(() => hook.result.current.toggle(a));
  act(() => h.found!({ scanId: id, candidate: a }));
  await new Promise((r) => setTimeout(r, 150));
  expect(hook.result.current.result!.candidates).toHaveLength(1);
  expect(hook.result.current.selection.has("a")).toBe(false);
});

test("scan-done reloads results and re-derives the ticks", async () => {
  const { hook, id } = await startScan();
  act(() => {
    h.found!({ scanId: id, candidate: cand({ id: "a", preTicked: true }) });
    h.found!({ scanId: id, candidate: cand({ id: "b", preTicked: true }) });
  });
  await waitFor(() => expect(hook.result.current.selection.size).toBe(2));

  // While sizing, "a" was refused (a repository inside it).
  h.api.getResults.mockResolvedValue(
    fresh({
      scanId: id,
      candidates: [
        cand({ id: "a", eligible: false, preTicked: false, reason: "Contains a git repository" }),
        cand({ id: "b", preTicked: true }),
      ],
    }),
  );
  act(() => h.done!({ scanId: id, skippedDirs: 0, cancelled: false }));
  await waitFor(() => expect(hook.result.current.selection.has("a")).toBe(false));
  expect(hook.result.current.selection.has("b")).toBe(true);
  expect(hook.result.current.scanning).toBe(false);
  expect(hook.result.current.result!.candidates.find((c) => c.id === "a")!.eligible).toBe(false);
});

test("unreadable settings while loading results is reported, not thrown", async () => {
  h.api.getResults.mockRejectedValue("Couldn't read settings, try again");
  const { result } = renderHook(() => useScan());
  await waitFor(() => expect(result.current.error).toBe("Couldn't read settings, try again"));
  expect(h.api.scanStart).not.toHaveBeenCalled();
});

test("a refused auto-scan is reported", async () => {
  h.api.getResults.mockResolvedValue(null);
  h.api.scanStart.mockRejectedValue("Couldn't read settings, try again");
  const { result } = renderHook(() => useScan());
  await waitFor(() => expect(result.current.error).toBe("Couldn't read settings, try again"));
  expect(result.current.scanning).toBe(false);
});

test("a refused Rescan keeps the results that were on screen", async () => {
  h.api.getResults.mockResolvedValue(fresh({ candidates: [cand({ id: "a", preTicked: true }), cand({ id: "b" })] }));
  const hook = renderHook(() => useScan());
  await waitFor(() => expect(hook.result.current.selection.has("a")).toBe(true));
  act(() => hook.result.current.toggle(cand({ id: "b" })));
  h.api.scanStart.mockRejectedValue("Sweep is busy");
  await act(() => hook.result.current.start().catch(() => {}));
  expect(hook.result.current.scanning).toBe(false);
  expect(hook.result.current.result!.scanId).toBe("old");
  expect(hook.result.current.result!.candidates.map((c) => c.id)).toEqual(["a", "b"]);
  expect([...hook.result.current.selection].sort()).toEqual(["a", "b"]);
});

test("scan-done keeps the user's mid-scan tick choices for rows still eligible", async () => {
  const { hook, id } = await startScan();
  const a = cand({ id: "a", preTicked: true });
  const b = cand({ id: "b", preTicked: false });
  const c = cand({ id: "c", preTicked: false });
  const d = cand({ id: "d", preTicked: true });
  act(() => {
    for (const x of [a, b, c, d]) h.found!({ scanId: id, candidate: x });
  });
  await waitFor(() => expect(hook.result.current.result!.candidates).toHaveLength(4));
  act(() => hook.result.current.toggle(a)); // untick a pre-ticked row
  act(() => hook.result.current.toggle(b)); // tick a row that was not pre-ticked
  act(() => hook.result.current.setGroup([c], true)); // tick via a group
  expect([...hook.result.current.selection].sort()).toEqual(["b", "c", "d"]);

  h.api.getResults.mockResolvedValue(
    fresh({
      scanId: id,
      candidates: [
        a,
        b,
        // Ticked by the user, then refused while sizing.
        cand({ id: "c", eligible: false, preTicked: false, reason: "Contains a git repository" }),
        d,
        cand({ id: "e", preTicked: true }),
      ],
    }),
  );
  act(() => h.done!({ scanId: id, skippedDirs: 0, cancelled: false }));
  await waitFor(() => expect(hook.result.current.result!.candidates).toHaveLength(5));
  expect([...hook.result.current.selection].sort()).toEqual(["b", "d", "e"]);
});

test("a new scan forgets the previous scan's tick choices", async () => {
  const { hook, id } = await startScan();
  const a = cand({ id: "a", preTicked: true });
  act(() => h.found!({ scanId: id, candidate: a }));
  await waitFor(() => expect(hook.result.current.selection.has("a")).toBe(true));
  act(() => hook.result.current.toggle(a));

  await act(() => hook.result.current.start());
  const id2 = hook.result.current.result!.scanId;
  h.api.getResults.mockResolvedValue(fresh({ scanId: id2, candidates: [a] }));
  act(() => h.done!({ scanId: id2, skippedDirs: 0, cancelled: false }));
  await waitFor(() => expect(hook.result.current.result!.scanId).toBe(id2));
  await waitFor(() => expect(hook.result.current.selection.has("a")).toBe(true));
});

test("Rescan before the first results load is not undone by that load", async () => {
  let resolveInitial!: (r: ScanResult) => void;
  h.api.getResults.mockReturnValueOnce(new Promise<ScanResult>((r) => (resolveInitial = r)));
  const hook = renderHook(() => useScan());
  await act(() => hook.result.current.start());
  const id = hook.result.current.result!.scanId;
  expect(id).not.toBe("old");

  await act(async () => resolveInitial(fresh({ candidates: [cand({ id: "stale", preTicked: true })] })));
  expect(hook.result.current.result!.scanId).toBe(id);
  expect(hook.result.current.selection.size).toBe(0);
  expect(h.api.scanStart).toHaveBeenCalledTimes(1);

  h.api.getResults.mockResolvedValue(fresh({ scanId: id, candidates: [cand({ id: "a", preTicked: true })] }));
  act(() => h.done!({ scanId: id, skippedDirs: 0, cancelled: false }));
  await waitFor(() => expect(hook.result.current.scanning).toBe(false));
  await waitFor(() => expect(hook.result.current.selection.has("a")).toBe(true));
});

test("a row first pre-ticked in the final results (a cache measured last) is ticked", async () => {
  const { hook, id } = await startScan();
  const npm = cacheCand({ id: "cache:npm", preTicked: false, tickReason: "Not measured yet" });
  act(() => h.found!({ scanId: id, candidate: npm }));
  await waitFor(() => expect(hook.result.current.result!.candidates).toHaveLength(1));
  expect(hook.result.current.selection.has("cache:npm")).toBe(false);
  h.api.getResults.mockResolvedValue(
    fresh({ scanId: id, candidates: [{ ...npm, size: 2 ** 31, preTicked: true, tickReason: null }] }),
  );
  act(() => h.done!({ scanId: id, skippedDirs: 0, cancelled: false }));
  await waitFor(() => expect(hook.result.current.selection.has("cache:npm")).toBe(true));
});

test("a row the backend refuses only at scan-done (a duplicate's refusal) loses its tick", async () => {
  const { hook, id } = await startScan();
  // Streamed eligible: npm pre-ticked, pip ticked by the user mid-scan.
  const npm = cacheCand({ id: "cache:npm", preTicked: true });
  const pip = cacheCand({ id: "cache:pip", folder: "pip cache", preTicked: false });
  act(() => {
    h.found!({ scanId: id, candidate: npm });
    h.found!({ scanId: id, candidate: pip });
  });
  await waitFor(() => expect(hook.result.current.result!.candidates).toHaveLength(2));
  expect(hook.result.current.selection.has("cache:npm")).toBe(true);
  act(() => hook.result.current.toggle(pip));
  act(() => hook.result.current.setGroup([npm], true)); // an explicit tick choice too
  expect([...hook.result.current.selection].sort()).toEqual(["cache:npm", "cache:pip"]);

  // At scan-done both come back refused: a second report of the same folder
  // was refused, and the row kept carries that refusal.
  h.api.getResults.mockResolvedValue(
    fresh({
      scanId: id,
      candidates: [
        { ...npm, eligible: false, preTicked: false, reason: "Contains a link; Sweep won't let a tool clean it" },
        { ...pip, eligible: false, preTicked: false, reason: "Contains a git repository" },
      ],
    }),
  );
  act(() => h.done!({ scanId: id, skippedDirs: 0, cancelled: false }));
  await waitFor(() => expect(hook.result.current.result!.candidates[0].eligible).toBe(false));
  expect(hook.result.current.selection.size).toBe(0);
});
