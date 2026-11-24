import { act, renderHook, waitFor } from "@testing-library/react";
import type { CandidateFound, ScanDone, ScanResult } from "../api";
import { cand } from "./testData";
import { useScan } from "./useScan";

const h = vi.hoisted(() => ({
  found: null as null | ((e: CandidateFound) => void),
  done: null as null | ((e: ScanDone) => void),
  api: {
    getResults: vi.fn(),
    scanStart: vi.fn(),
    scanCancel: vi.fn(),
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
