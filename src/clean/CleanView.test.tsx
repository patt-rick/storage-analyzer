import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { Candidate, CleanItemResult, CleanResponse, Settings } from "../api";
import { humanSize } from "../format";
import { CleanView, cleanSummary } from "./CleanView";
import { cacheCand, cand } from "./testData";

const h = vi.hoisted(() => ({
  api: {
    getResults: vi.fn(),
    scanStart: vi.fn(),
    scanCancel: vi.fn(),
    scanStatus: vi.fn(),
    clean: vi.fn(),
    cleanCancel: vi.fn(),
    getSettings: vi.fn(),
    setSettings: vi.fn(),
    reveal: vi.fn(),
    listDrives: vi.fn(),
  },
  scan: null as null | Record<string, unknown>,
  closeBlocked: null as null | (() => void),
  cleanDone: null as null | (() => void),
  progress: null as null | ((r: CleanItemResult) => void),
}));

vi.mock("../api", () => ({
  api: h.api,
  events: {
    onFound: () => Promise.resolve(() => {}),
    onSized: () => Promise.resolve(() => {}),
    onDone: () => Promise.resolve(() => {}),
    onCleanProgress: (cb: (r: CleanItemResult) => void) => {
      h.progress = cb;
      return Promise.resolve(() => {});
    },
    onCleanDone: (cb: () => void) => {
      h.cleanDone = cb;
      return Promise.resolve(() => {});
    },
    onCloseBlocked: (cb: () => void) => {
      h.closeBlocked = cb;
      return Promise.resolve(() => {});
    },
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("./useScan", () => ({ useScan: () => h.scan }));

const settings = (over: Partial<Settings> = {}): Settings => ({
  roots: [],
  nameExclusions: [],
  pathExclusions: [],
  ageDays: 30,
  dryRun: false,
  autostart: true,
  reminderGb: 20,
  ...over,
});

function fakeScan(candidates: Candidate[], selection: string[]) {
  h.scan = {
    result: { scanId: "s1", startedAt: 0, finishedAt: 1, candidates, skippedDirs: 0, cancelled: false },
    selection: new Set(selection),
    scanning: false,
    error: null,
    start: vi.fn().mockResolvedValue(undefined),
    reload: vi.fn().mockResolvedValue(null),
    cancel: vi.fn(),
    toggle: vi.fn(),
    setGroup: vi.fn(),
    markExcluded: vi.fn(),
  };
}

beforeAll(() => {
  // Give the virtualized list a size so its rows render.
  for (const k of ["offsetHeight", "clientHeight"]) {
    Object.defineProperty(HTMLElement.prototype, k, { configurable: true, get: () => 600 });
  }
  for (const k of ["offsetWidth", "clientWidth"]) {
    Object.defineProperty(HTMLElement.prototype, k, { configurable: true, get: () => 800 });
  }
});

beforeEach(() => {
  vi.clearAllMocks();
  h.api.getSettings.mockResolvedValue(settings());
  h.api.scanStatus.mockResolvedValue({ busy: "idle", scanId: null, cleanDone: 0, cleanTotal: 0 });
  h.api.clean.mockResolvedValue({ results: [], notes: [] });
  fakeScan(
    [cand({ id: "a", size: 1000 }), cand({ id: "b", size: 2000, eligible: false, reason: "Excluded by you" })],
    ["a", "b"],
  );
});

async function confirm() {
  fireEvent.click(screen.getByRole("button", { name: /^Reclaim/ }));
  const dialog = await screen.findByRole("dialog", { name: /^(Reclaim|Dry run)/ });
  return dialog;
}

test("only eligible ticked ids are sent to clean", async () => {
  render(<CleanView />);
  const dialog = await confirm();
  expect(dialog.textContent).toContain("1 folder will be permanently deleted");
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  await waitFor(() => expect(h.api.clean).toHaveBeenCalledWith("s1", ["a"], false));
});

test("clean gets the dry-run flag the dialog showed", async () => {
  render(<CleanView />);
  h.api.getSettings.mockResolvedValue(settings({ dryRun: true }));
  await confirm();
  // Settings change after the dialog opened; the confirmed mode still wins.
  h.api.getSettings.mockResolvedValue(settings({ dryRun: false }));
  fireEvent.click(screen.getByRole("button", { name: "Run dry run" }));
  await waitFor(() => expect(h.api.clean).toHaveBeenCalledWith("s1", ["a"], true));
});

test("unreadable settings are shown to the user", async () => {
  h.api.getSettings.mockRejectedValue("Couldn't read settings, try again");
  render(<CleanView />);
  expect((await screen.findByRole("alert")).textContent).toBe("Couldn't read settings, try again");
  fireEvent.click(screen.getByRole("button", { name: /^Reclaim/ }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(h.api.clean).not.toHaveBeenCalled();
});

test("a refused clean is shown to the user", async () => {
  h.api.clean.mockRejectedValue("C:\\p\\node_modules can't be cleaned: Contains a git repository");
  render(<CleanView />);
  await confirm();
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  expect((await screen.findByRole("alert")).textContent).toBe(
    "C:\\p\\node_modules can't be cleaned: Contains a git repository",
  );
});

test("hook errors are shown to the user", async () => {
  h.scan!.error = "Couldn't read settings, try again";
  render(<CleanView />);
  expect((await screen.findByRole("alert")).textContent).toBe("Couldn't read settings, try again");
});

test("settings panel shows a read error instead of a blank screen", async () => {
  render(<CleanView />);
  await waitFor(() => expect(h.api.getSettings).toHaveBeenCalled());
  h.api.getSettings.mockRejectedValue("Couldn't read settings, try again");
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  const dialog = await screen.findByRole("dialog", { name: "Settings" });
  await waitFor(() => expect(dialog.textContent).toContain("Couldn't read settings, try again"));
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

async function neverSweepVia(path: string) {
  fakeScan([cand({ id: "a", path, size: 1000 })], ["a"]);
  render(<CleanView />);
  const box = await screen.findByRole("checkbox", { name: "node_modules" });
  fireEvent.contextMenu(box.parentElement!);
  fireEvent.click(screen.getByRole("menuitem", { name: "Never sweep this" }));
  await waitFor(() => expect(h.scan!.markExcluded).toHaveBeenCalledWith("a"));
}

test("Never sweep this adds the path once", async () => {
  h.api.getSettings.mockResolvedValue(settings({ pathExclusions: ["D:\\keep"] }));
  await neverSweepVia("C:\\p\\node_modules");
  expect(h.api.setSettings).toHaveBeenCalledWith(
    expect.objectContaining({ pathExclusions: ["D:\\keep", "C:\\p\\node_modules"] }),
  );
});

test("Never sweep this does not duplicate an exclusion that differs only in case", async () => {
  h.api.getSettings.mockResolvedValue(settings({ pathExclusions: ["c:\\P\\Node_Modules\\"] }));
  await neverSweepVia("C:\\p\\node_modules");
  expect(h.api.setSettings).not.toHaveBeenCalled();
});

async function runClean(dryRun: boolean, results: CleanItemResult[]) {
  h.api.getSettings.mockResolvedValue(settings({ dryRun }));
  h.api.clean.mockResolvedValue({ results, notes: [] });
  render(<CleanView />);
  await confirm();
  fireEvent.click(screen.getByRole("button", { name: dryRun ? "Run dry run" : "Delete permanently" }));
  return screen.findByRole("status");
}

test("a dry run where everything was skipped says nothing would be freed", async () => {
  const s = await runClean(true, [
    { id: "a", outcome: { status: "skipped", reason: "In use" } },
    { id: "b", outcome: { status: "skipped", reason: "Gone" } },
  ]);
  expect(s.textContent).toContain("Dry run: nothing would be freed; 2 skipped.");
});

test("a real clean counts partly freed folders among the freed ones", async () => {
  const s = await runClean(false, [
    { id: "a", outcome: { status: "freed", bytes: 1000 } },
    { id: "b", outcome: { status: "partial", freed: 500, reason: "A file was locked" } },
    { id: "c", outcome: { status: "failed", reason: "Access denied" } },
  ]);
  expect(s.textContent).toContain(`Freed ${humanSize(1500)} from 2 folders; 1 partly freed, 1 failed.`);
  expect(s.textContent).toContain("A file was locked");
  expect(s.textContent).toContain("Access denied");
});

test("problem lines name the item in visible text", async () => {
  fakeScan(
    [cand({ id: "a", path: "C:\p\node_modules", size: 1000 }), cacheCand({ id: "cache:npm", size: 2000 })],
    ["a", "cache:npm"],
  );
  const s = await runClean(false, [
    { id: "a", outcome: { status: "failed", reason: "Access denied" } },
    { id: "cache:npm", outcome: { status: "skipped", reason: "npm is running" } },
  ]);
  expect(s.textContent).toContain("C:\p\node_modules: failed: Access denied");
  expect(s.textContent).toContain("npm cache: skipped: npm is running");
});

test("a dry run's note is shown next to the item it is about", async () => {
  fakeScan(
    [cacheCand({ id: "cache:pnpm", folder: "pnpm store", size: 2000 }), cacheCand({ id: "cache:npm", size: 1000 })],
    ["cache:pnpm", "cache:npm"],
  );
  const s = await runClean(true, [
    { id: "cache:pnpm", outcome: { status: "dryRun", bytes: 2000, note: "A prune frees only what no project uses" } },
    { id: "cache:npm", outcome: { status: "dryRun", bytes: 1000 } },
  ]);
  expect(s.textContent).toContain("pnpm store: A prune frees only what no project uses");
  expect(s.textContent).not.toContain("npm cache");
});

test("a real clean that freed nothing does not claim to be a dry run or a success", async () => {
  const s = await runClean(false, [{ id: "a", outcome: { status: "skipped", reason: "In use" } }]);
  expect(s.textContent).toContain("Nothing was freed; 1 skipped.");
});

test("saving settings reloads the results so new exclusions show", async () => {
  h.api.setSettings.mockResolvedValue(undefined);
  render(<CleanView />);
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  fireEvent.click(await screen.findByRole("button", { name: "Save" }));
  await waitFor(() => expect(h.scan!.reload).toHaveBeenCalled());
});

test("cancelling settings does not reload", async () => {
  render(<CleanView />);
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  await screen.findByRole("button", { name: "Save" });
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(h.scan!.reload).not.toHaveBeenCalled();
});

test("Never sweep this is disabled while a clean runs", async () => {
  let finish!: (r: CleanResponse) => void;
  h.api.clean.mockReturnValue(new Promise((r) => (finish = r)));
  render(<CleanView />);
  await confirm();
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  await waitFor(() => expect(h.api.clean).toHaveBeenCalled());
  const [box] = await screen.findAllByRole("checkbox", { name: "node_modules" });
  fireEvent.contextMenu(box.parentElement!);
  const item = screen.getByRole("menuitem", { name: "Never sweep this" }) as HTMLButtonElement;
  expect(item.disabled).toBe(true);
  fireEvent.click(item);
  expect(h.api.setSettings).not.toHaveBeenCalled();
  await act(async () => finish({ results: [], notes: [] }));
});

test("closing mid-clean explains why the window stays open", async () => {
  render(<CleanView />);
  await waitFor(() => expect(h.closeBlocked).not.toBeNull());
  act(() => h.closeBlocked!());
  expect((await screen.findByRole("alert")).textContent).toContain("Cleaning — wait for it to finish");
});

test("the close-blocked message goes once the clean ends", async () => {
  let finish!: (r: CleanResponse) => void;
  h.api.clean.mockReturnValue(new Promise((r) => (finish = r)));
  render(<CleanView />);
  await confirm();
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  await waitFor(() => expect(h.closeBlocked).not.toBeNull());
  act(() => h.closeBlocked!());
  expect((await screen.findByRole("alert")).textContent).toContain("Cleaning — wait for it to finish");
  await act(async () => finish({ results: [], notes: [] }));
  expect(screen.queryByText(/wait for it to finish/)).toBeNull();
});

test("an error from the clean stays after a refused close", async () => {
  let fail!: (e: unknown) => void;
  h.api.clean.mockReturnValue(new Promise((_, rej) => (fail = rej)));
  render(<CleanView />);
  await confirm();
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  await waitFor(() => expect(h.closeBlocked).not.toBeNull());
  act(() => h.closeBlocked!());
  await screen.findByText(/wait for it to finish/);
  await act(async () => fail("Disk on fire"));
  expect((await screen.findByRole("alert")).textContent).toContain("Disk on fire");
});

test("closing mid-clean offers to stop after the current items and close", async () => {
  h.api.cleanCancel.mockResolvedValue(undefined);
  render(<CleanView />);
  await waitFor(() => expect(h.closeBlocked).not.toBeNull());
  act(() => h.closeBlocked!());
  fireEvent.click(await screen.findByRole("button", { name: "Stop after current items and close" }));
  expect(h.api.cleanCancel).toHaveBeenCalledWith(true);
});

test("a running clean can be stopped after the current items", async () => {
  let finish!: (r: CleanResponse) => void;
  h.api.clean.mockReturnValue(new Promise((r) => (finish = r)));
  h.api.cleanCancel.mockResolvedValue(undefined);
  render(<CleanView />);
  expect(screen.queryByRole("button", { name: "Stop after current items" })).toBeNull();
  await confirm();
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  fireEvent.click(await screen.findByRole("button", { name: "Stop after current items" }));
  expect(h.api.cleanCancel).toHaveBeenCalledWith(false);
  await act(async () => finish({ results: [], notes: [] }));
  expect(screen.queryByRole("button", { name: "Stop after current items" })).toBeNull();
});

test("a clean already running when the page loads is shown, stoppable, until it ends", async () => {
  h.api.scanStatus.mockResolvedValue({ busy: "cleaning", scanId: null, cleanDone: 2, cleanTotal: 5 });
  h.api.cleanCancel.mockResolvedValue(undefined);
  render(<CleanView />);
  expect(await screen.findByRole("button", { name: "Cleaning 2/5…" })).toBeTruthy();
  act(() => h.progress!({ id: "x", outcome: { status: "freed", bytes: 1 } }));
  expect(await screen.findByRole("button", { name: "Cleaning 3/5…" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Stop after current items" }));
  expect(h.api.cleanCancel).toHaveBeenCalledWith(false);
  act(() => h.cleanDone!());
  await waitFor(() => expect(screen.queryByRole("button", { name: /^Cleaning/ })).toBeNull());
  expect(h.scan!.reload).toHaveBeenCalled();
});

test("the close-blocked message goes when an attached clean ends", async () => {
  h.api.scanStatus.mockResolvedValue({ busy: "cleaning", scanId: null, cleanDone: 2, cleanTotal: 5 });
  render(<CleanView />);
  await screen.findByRole("button", { name: "Cleaning 2/5…" });
  act(() => h.closeBlocked!());
  await screen.findByText(/wait for it to finish/);
  act(() => h.cleanDone!());
  await waitFor(() => expect(screen.queryByText(/wait for it to finish/)).toBeNull());
});

test("a clean that ends while the page attaches is not shown forever", async () => {
  // Its clean-done may be handled before the status reply: ask again.
  h.api.scanStatus
    .mockResolvedValueOnce({ busy: "cleaning", scanId: null, cleanDone: 2, cleanTotal: 5 })
    .mockResolvedValue({ busy: "idle", scanId: null, cleanDone: 0, cleanTotal: 0 });
  render(<CleanView />);
  await waitFor(() => expect(h.scan!.reload).toHaveBeenCalled());
  expect(screen.queryByRole("button", { name: /^Cleaning/ })).toBeNull();
});

test("a clean the backend forced into a dry run is summarised as one", async () => {
  const s = await runClean(false, [{ id: "a", outcome: { status: "dryRun", bytes: 1000 } }]);
  expect(s.textContent).toContain(`Dry run: would free ${humanSize(1000)} from 1 folder.`);
});

test("summary mode comes from the outcomes, the snapshot only when they can't tell", () => {
  const dry = [{ id: "a", outcome: { status: "dryRun" as const, bytes: 1 } }];
  const freed = [{ id: "a", outcome: { status: "freed" as const, bytes: 1 } }];
  const skipped = [{ id: "a", outcome: { status: "skipped" as const, reason: "x" } }];
  expect(cleanSummary(dry, false)).toMatch(/^Dry run/);
  expect(cleanSummary(freed, true)).toMatch(/^Freed/);
  expect(cleanSummary(skipped, true)).toMatch(/^Dry run/);
  expect(cleanSummary(skipped, false)).toMatch(/^Nothing was freed/);
});

test("a failed history write is shown after the clean", async () => {
  h.api.clean.mockResolvedValue({
    results: [{ id: "a", outcome: { status: "freed", bytes: 1000 } }],
    notes: ["Couldn't write the clean history: disk full"],
  });
  render(<CleanView />);
  await confirm();
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  expect((await screen.findByRole("status")).textContent).toContain("Couldn't write the clean history: disk full");
});

test("confirming twice cleans once", async () => {
  let finish!: (r: CleanResponse) => void;
  h.api.clean.mockReturnValue(new Promise((r) => (finish = r)));
  render(<CleanView />);
  await confirm();
  const del = screen.getByRole("button", { name: "Delete permanently" });
  act(() => {
    del.click();
    del.click();
  });
  await waitFor(() => expect(h.api.clean).toHaveBeenCalled());
  await act(async () => finish({ results: [], notes: [] }));
  expect(h.api.clean).toHaveBeenCalledTimes(1);
});

test("the clean summary counts items once caches are in", () => {
  const results = [
    { id: "a", outcome: { status: "freed" as const, bytes: 10 } },
    { id: "cache:npm", outcome: { status: "freed" as const, bytes: 10 } },
  ];
  const items = [cand({ id: "a" }), cacheCand({ id: "cache:npm" })];
  expect(cleanSummary(results, false, items)).toMatch(/from 2 items/);
  expect(cleanSummary(results, false)).toMatch(/from 2 folders/);
});
