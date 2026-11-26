import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { Candidate, CleanItemResult, CleanResponse, Settings } from "../api";
import { humanSize } from "../format";
import { CleanView, cleanSummary } from "./CleanView";
import { androidCand, cacheCand, cand, dockerCand } from "./testData";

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
  rescan: null as null | (() => void),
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
    onRescanRequested: (cb: () => void) => {
      h.rescan = cb;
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
  recycle: false,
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
  h.rescan = null;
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
  await waitFor(() => expect(h.api.clean).toHaveBeenCalledWith("s1", ["a"], false, false));
});

test("clean gets the dry-run flag the dialog showed", async () => {
  render(<CleanView />);
  h.api.getSettings.mockResolvedValue(settings({ dryRun: true }));
  await confirm();
  // Settings change after the dialog opened; the confirmed mode still wins.
  h.api.getSettings.mockResolvedValue(settings({ dryRun: false }));
  fireEvent.click(screen.getByRole("button", { name: "Run dry run" }));
  await waitFor(() => expect(h.api.clean).toHaveBeenCalledWith("s1", ["a"], true, false));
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

test("a running clean can be stopped after the current items", async () => {
  let finish!: (r: CleanResponse) => void;
  h.api.clean.mockReturnValue(new Promise((r) => (finish = r)));
  h.api.cleanCancel.mockResolvedValue(undefined);
  render(<CleanView />);
  expect(screen.queryByRole("button", { name: "Stop after current items" })).toBeNull();
  await confirm();
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  fireEvent.click(await screen.findByRole("button", { name: "Stop after current items" }));
  expect(h.api.cleanCancel).toHaveBeenCalledWith();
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
  expect(h.api.cleanCancel).toHaveBeenCalledWith();
  act(() => h.cleanDone!());
  await waitFor(() => expect(screen.queryByRole("button", { name: /^Cleaning/ })).toBeNull());
  expect(h.scan!.reload).toHaveBeenCalled();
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

test("Rescan now in the tray starts a scan when Sweep is idle", async () => {
  render(<CleanView />);
  await waitFor(() => expect(h.rescan).not.toBeNull());
  act(() => h.rescan!());
  expect(h.scan!.start).toHaveBeenCalledTimes(1);
});

test("Rescan now in the tray is ignored while the confirm dialog is open", async () => {
  render(<CleanView />);
  await confirm();
  act(() => h.rescan!());
  expect(h.scan!.start).not.toHaveBeenCalled();
});

test("Rescan now in the tray is ignored while Settings is open", async () => {
  render(<CleanView />);
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  await screen.findByRole("dialog", { name: "Settings" });
  act(() => h.rescan!());
  expect(h.scan!.start).not.toHaveBeenCalled();
});

test("Rescan now in the tray is ignored while a clean runs", async () => {
  let finish!: (r: CleanResponse) => void;
  h.api.clean.mockReturnValue(new Promise((r) => (finish = r)));
  render(<CleanView />);
  await confirm();
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  await waitFor(() => expect(h.api.clean).toHaveBeenCalled());
  act(() => h.rescan!());
  expect(h.scan!.start).not.toHaveBeenCalled();
  await act(async () => finish({ results: [], notes: [] }));
});

test("a Docker row offers no right-click menu (no folder to reveal or exclude)", async () => {
  fakeScan([dockerCand({ id: "docker:build-cache", size: 1000 }), cand({ id: "a", size: 1000 })], []);
  render(<CleanView />);
  const box = await screen.findByRole("checkbox", { name: "Build cache" });
  fireEvent.contextMenu(box.parentElement!);
  expect(screen.queryByRole("menu")).toBeNull();
  // A folder row still has it.
  const [folder] = await screen.findAllByRole("checkbox", { name: "node_modules" });
  fireEvent.contextMenu(folder.parentElement!);
  expect(screen.getByRole("menu")).toBeTruthy();
});

test("an Android row is a folder: its right-click menu is offered", async () => {
  fakeScan([androidCand({ id: "android:build-tools:35.0.0", size: 1000 })], []);
  render(<CleanView />);
  const box = await screen.findByRole("checkbox", { name: "Build-tools 35.0.0" });
  fireEvent.contextMenu(box.parentElement!);
  expect(screen.getByRole("menuitem", { name: "Reveal in Explorer" })).toBeTruthy();
});

test("a clean that recycled says so and that the space comes back later", () => {
  const r = (id: string, bytes: number): CleanItemResult => ({ id, outcome: { status: "recycled", bytes } });
  expect(cleanSummary([r("a", 1000), r("b", 2000)], false)).toBe(
    `Moved ${humanSize(3000)} from 2 folders to the Recycle Bin (the space comes back when the bin is emptied).`,
  );
  const mixed: CleanItemResult[] = [r("a", 1000), { id: "c", outcome: { status: "freed", bytes: 500 } }];
  expect(cleanSummary(mixed, false)).toBe(
    `Freed ${humanSize(500)} from 1 folder; moved ${humanSize(1000)} from 1 folder to the Recycle Bin.`,
  );
});

test("Recycle Bin mode is sent with the clean the user confirmed", async () => {
  h.api.getSettings.mockResolvedValue(settings({ recycle: true }));
  render(<CleanView />);
  await confirm();
  expect(screen.getByRole("button", { name: "Move to Recycle Bin" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Move to Recycle Bin" }));
  await waitFor(() => expect(h.api.clean).toHaveBeenCalled());
  expect(h.api.clean.mock.calls[0][3]).toBe(true);
});

test("part of an item in the bin is never counted as freed", () => {
  const results: CleanItemResult[] = [
    { id: "a", outcome: { status: "partlyRecycled", bytes: 1000, reason: "settings file stayed" } },
  ];
  expect(cleanSummary(results, false)).toBe(
    `Moved ${humanSize(1000)} from 1 folder to the Recycle Bin (the space comes back when the bin is emptied); 1 partly moved.`,
  );
});

describe("finding items", () => {
  const web = cand({ id: "w", project: "C:\\code\\web", folder: "node_modules", size: 3000 });
  const webDist = cand({ id: "wd", project: "C:\\code\\web", folder: "dist", size: 100 });
  const api = cand({ id: "p", project: "C:\\code\\api", folder: "target", size: 2000 });
  const npm = cacheCand({ id: "cache:npm", folder: "npm cache", size: 500 });
  // The list's checkboxes, top to bottom.
  const names = () =>
    Array.from(document.querySelectorAll(".list input[type=checkbox]")).map((b) => b.getAttribute("aria-label"));

  test("search shows only matching rows, and a group checkbox ticks only those", async () => {
    fakeScan([web, webDist, api, npm], []);
    render(<CleanView />);
    await screen.findByRole("checkbox", { name: "target" });
    fireEvent.change(screen.getByRole("searchbox", { name: "Search" }), { target: { value: "web node" } });
    expect(names()).toEqual(["All shown in C:\\code\\web", "node_modules"]);
    fireEvent.click(screen.getByRole("checkbox", { name: "All shown in C:\\code\\web" }));
    expect(h.scan!.setGroup).toHaveBeenCalledWith([web], true);
  });

  test("Escape clears the search box", async () => {
    fakeScan([web, api], []);
    render(<CleanView />);
    const box = screen.getByRole("searchbox", { name: "Search" });
    fireEvent.change(box, { target: { value: "web" } });
    fireEvent.keyDown(box, { key: "Escape" });
    expect((box as HTMLInputElement).value).toBe("");
  });

  test("ticked items a filter hides are named, still cleaned, and Show all brings them back", async () => {
    fakeScan([web, api, npm], ["p", "cache:npm"]);
    render(<CleanView />);
    await screen.findByRole("checkbox", { name: "target" });
    fireEvent.click(screen.getByRole("button", { name: "Caches" }));
    expect(screen.queryByRole("checkbox", { name: "target" })).toBeNull();
    expect(screen.getByText(/1 ticked item .* not shown: Reclaim still cleans it/)).toBeTruthy();
    const dialog = await confirm();
    expect(dialog.textContent).toContain("2 items");
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    fireEvent.click(screen.getByRole("button", { name: "Show all" }));
    expect(screen.getByRole("checkbox", { name: "target" })).toBeTruthy();
    expect(screen.queryByText(/not shown/)).toBeNull();
  });

  test("Ticked only keeps a row on screen after it is unticked, and warns of rows ticked since", async () => {
    fakeScan([web, api], ["p"]);
    const { rerender } = render(<CleanView />);
    await screen.findByRole("checkbox", { name: "target" });
    fireEvent.click(screen.getByRole("checkbox", { name: "Ticked only" }));
    expect(names()).toEqual(["All shown in C:\\code\\api", "target"]);
    // Unticked, then web ticked meanwhile (e.g. pre-ticked by a running scan).
    h.scan = { ...h.scan!, selection: new Set(["w"]) };
    rerender(<CleanView />);
    expect(names()).toEqual(["All shown in C:\\code\\api", "target"]);
    expect(screen.getByText(/1 ticked item .* not shown/)).toBeTruthy();
  });

  test("a new scan switches Ticked only off", async () => {
    fakeScan([web, api], ["p"]);
    const { rerender } = render(<CleanView />);
    fireEvent.click(screen.getByRole("checkbox", { name: "Ticked only" }));
    h.scan = { ...h.scan!, result: { ...(h.scan!.result as object), scanId: "s2" } };
    rerender(<CleanView />);
    await waitFor(() =>
      expect((screen.getByRole("checkbox", { name: "Ticked only" }) as HTMLInputElement).checked).toBe(false),
    );
  });

  test("a refused rescan keeps Ticked only on", async () => {
    fakeScan([web, api], ["p"]);
    const { rerender } = render(<CleanView />);
    const only = () => (screen.getByRole("checkbox", { name: "Ticked only" }) as HTMLInputElement).checked;
    fireEvent.click(screen.getByRole("checkbox", { name: "Ticked only" }));
    const old = h.scan!;
    // Rescan shows a new, empty scan; the backend refuses; the old one comes back.
    h.scan = { ...old, scanning: true, result: { ...(old.result as object), scanId: "s2", candidates: [] } };
    rerender(<CleanView />);
    h.scan = old;
    rerender(<CleanView />);
    await act(async () => {});
    expect(only()).toBe(true);
  });

  test("ticked items in a closed group count as not shown", async () => {
    fakeScan([web, api], ["w"]);
    render(<CleanView />);
    await screen.findByRole("checkbox", { name: "node_modules" });
    expect(screen.queryByText(/not shown/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "C:\\code\\web" }));
    expect(screen.getByText(/1 ticked item .* not shown/)).toBeTruthy();
  });

  test("search matches the path", async () => {
    const deep = cand({ id: "d", project: "C:\\x", folder: "dist", path: "C:\\x\\packages\\ui\\dist" });
    fakeScan([deep, api], []);
    render(<CleanView />);
    await screen.findByRole("checkbox", { name: "dist" });
    fireEvent.change(screen.getByRole("searchbox", { name: "Search" }), { target: { value: "packages/ui" } });
    expect(names()).toEqual(["All shown in C:\\x", "dist"]);
  });

  test("a collapsed group hides its rows but still says what is ticked in it", async () => {
    fakeScan([web, webDist, api], ["w"]);
    render(<CleanView />);
    await screen.findByRole("checkbox", { name: "dist" });
    const head = screen.getByRole("button", { name: "C:\\code\\web" });
    expect(head.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(head);
    expect(head.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("checkbox", { name: "dist" })).toBeNull();
    expect(screen.getByText(`2 items · 1 ticked (${humanSize(3000)})`)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Collapse all" }));
    expect(screen.queryByRole("checkbox", { name: "target" })).toBeNull();
    // Starting a search opens every group again.
    fireEvent.change(screen.getByRole("searchbox", { name: "Search" }), { target: { value: "code" } });
    expect(screen.getByRole("checkbox", { name: "target" })).toBeTruthy();
  });

  test("sort by name orders the groups", async () => {
    fakeScan([web, api], []);
    render(<CleanView />);
    await screen.findByRole("checkbox", { name: "target" });
    expect(names()[0]).toBe("All in C:\\code\\web");
    fireEvent.click(screen.getByRole("button", { name: "Name" }));
    expect(names()[0]).toBe("All in C:\\code\\api");
  });

  test("kind chips are offered only for kinds in the scan", async () => {
    fakeScan([web, npm], []);
    render(<CleanView />);
    await screen.findByRole("checkbox", { name: "npm cache" });
    expect(screen.getByRole("button", { name: "Caches" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Docker" })).toBeNull();
  });

  test("when nothing matches, the list says so and offers to clear the filters", async () => {
    fakeScan([web], []);
    render(<CleanView />);
    await screen.findByRole("checkbox", { name: "node_modules" });
    fireEvent.change(screen.getByRole("searchbox", { name: "Search" }), { target: { value: "zzz" } });
    expect(screen.getByText(/No items match/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Clear filters" }));
    expect(screen.getByRole("checkbox", { name: "node_modules" })).toBeTruthy();
  });

  test("an empty scan is not blamed on the filters", () => {
    fakeScan([], []);
    render(<CleanView />);
    fireEvent.change(screen.getByRole("searchbox", { name: "Search" }), { target: { value: "zzz" } });
    expect(screen.queryByText(/No items match/)).toBeNull();
  });
});
