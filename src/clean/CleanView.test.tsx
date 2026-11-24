import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { Candidate, Settings } from "../api";
import { CleanView } from "./CleanView";
import { cand } from "./testData";

const h = vi.hoisted(() => ({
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
  scan: null as null | Record<string, unknown>,
}));

vi.mock("../api", () => ({
  api: h.api,
  events: {
    onFound: () => Promise.resolve(() => {}),
    onSized: () => Promise.resolve(() => {}),
    onDone: () => Promise.resolve(() => {}),
    onCleanProgress: () => Promise.resolve(() => {}),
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

beforeEach(() => {
  vi.clearAllMocks();
  h.api.getSettings.mockResolvedValue(settings());
  h.api.clean.mockResolvedValue([]);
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
