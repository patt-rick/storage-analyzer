import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { humanSize } from "../format";
import type { NodeView, ScanProgress, ScanSummary } from "./exploreApi";
import { crumbs, ExploreView, joinPath, MAX_ROWS } from "./ExploreView";
import { SYSTEM_EXCLUDES } from "./exclusions";

const h = vi.hoisted(() => ({
  api: {
    listDrives: vi.fn(),
    scan: vi.fn(),
    getChildren: vi.fn(),
    getTreemap: vi.fn(),
    getLargestFiles: vi.fn(),
    getTypeBreakdown: vi.fn(),
    openInExplorer: vi.fn(),
    onScanProgress: vi.fn(),
  },
  progress: null as null | ((p: ScanProgress) => void),
  unlisten: vi.fn(),
  open: vi.fn(),
}));
vi.mock("./exploreApi", () => ({ exploreApi: h.api }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: h.open }));

const GB = 1 << 30;
const summary = (over: Partial<ScanSummary> = {}): ScanSummary => ({
  root_path: "C:\\",
  total_bytes: 5 * GB,
  item_count: 1234,
  inaccessible: 0,
  excluded: 0,
  drive_total: 100 * GB,
  drive_free: 40 * GB,
  ...over,
});
const node = (name: string, size: number, dir = true, kids = 1, parent = "C:\\"): NodeView => ({
  name,
  path: joinPath(parent, name),
  size,
  is_dir: dir,
  child_count: kids,
});

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  h.progress = null;
  h.api.listDrives.mockResolvedValue([
    { name: "C:\\", total: 100 * GB, free: 40 * GB },
    { name: "D:\\", total: 50 * GB, free: 10 * GB },
  ]);
  h.api.onScanProgress.mockImplementation((cb: (p: ScanProgress) => void) => {
    h.progress = cb;
    return Promise.resolve(h.unlisten);
  });
  h.api.scan.mockResolvedValue(summary());
  h.api.getChildren.mockResolvedValue([node("Users", 3 * GB), node("pagefile.sys", 2 * GB, false, 0), node("Empty", 0, true, 0)]);
  h.api.getTreemap.mockResolvedValue([]);
  h.api.getLargestFiles.mockResolvedValue([{ name: "big.iso", path: "C:\\big.iso", size: GB }]);
  h.api.getTypeBreakdown.mockResolvedValue([{ category: "Video", bytes: 3 * GB, count: 7 }]);
  h.api.openInExplorer.mockResolvedValue(undefined);
});

async function scanned() {
  render(<ExploreView />);
  await screen.findByRole("button", { name: "C:" });
  fireEvent.click(screen.getByRole("button", { name: "Scan" }));
  await screen.findByText(/pagefile\.sys/);
}

test("breadcrumbs join from a drive root and from a folder", () => {
  expect(crumbs("C:\\", "C:\\Users\\me").map((c) => c.path)).toEqual(["C:\\", "C:\\Users", "C:\\Users\\me"]);
  expect(crumbs("D:\\code", "D:\\code\\app").map((c) => [c.label, c.path])).toEqual([
    ["D:\\code", "D:\\code"],
    ["app", "D:\\code\\app"],
  ]);
  expect(crumbs("C:\\", "")).toEqual([]);
});

test("drives are listed and the first is preselected", async () => {
  render(<ExploreView />);
  expect(await screen.findByRole("button", { name: "C:" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "C:" }).className).toContain("active");
  expect(screen.getByText(`${humanSize(40 * GB)} free / ${humanSize(100 * GB)}`)).toBeTruthy();
});

test("a scan sends the exclusions, listens first, and shows the summary", async () => {
  await scanned();
  expect(h.api.onScanProgress.mock.invocationCallOrder[0]).toBeLessThan(h.api.scan.mock.invocationCallOrder[0]);
  expect(h.api.scan).toHaveBeenCalledWith("C:\\", SYSTEM_EXCLUDES);
  const s = screen.getByTestId("explore-summary").textContent!;
  expect(s).toContain(`Scanned: ${humanSize(5 * GB)}`);
  expect(s).toContain("1,234 files");
  expect(s).not.toContain("inaccessible");
  expect(s).toContain(`Drive: ${humanSize(40 * GB)} free / ${humanSize(100 * GB)}`);
  expect(h.unlisten).toHaveBeenCalled();
  expect(h.api.getLargestFiles).toHaveBeenCalledWith(50);
});

test("progress reads like the old view and its bar is relative to the drive", async () => {
  let finish!: (s: ScanSummary) => void;
  h.api.scan.mockReturnValue(new Promise((r) => (finish = r)));
  render(<ExploreView />);
  await screen.findByRole("button", { name: "C:" });
  fireEvent.click(screen.getByRole("button", { name: "Scan" }));
  await waitFor(() => expect(h.progress).not.toBeNull());
  expect((screen.getByRole("button", { name: "Scan" }) as HTMLButtonElement).disabled).toBe(true);
  act(() => h.progress!({ files: 1500, bytes: 25 * GB, inaccessible: 2, excluded: 0, done: false }));
  expect(screen.getByText(`1,500 files · ${humanSize(25 * GB)} · 2 skipped`)).toBeTruthy();
  expect((document.querySelector(".bar-fill") as HTMLElement).style.width).toBe("25%");
  await act(async () => finish(summary()));
});

test("a picked folder scans with a 40% bar and its name as the title", async () => {
  h.open.mockResolvedValue("D:\\code\\app");
  let finish!: (s: ScanSummary) => void;
  h.api.scan.mockReturnValue(new Promise((r) => (finish = r)));
  render(<ExploreView />);
  await screen.findByRole("button", { name: "C:" });
  fireEvent.click(screen.getByRole("button", { name: "Choose folder" }));
  expect(await screen.findByText("app")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Scan" }));
  await waitFor(() => expect(h.progress).not.toBeNull());
  act(() => h.progress!({ files: 1, bytes: 1, inaccessible: 0, excluded: 0, done: false }));
  expect((document.querySelector(".bar-fill") as HTMLElement).style.width).toBe("40%");
  expect(h.api.scan.mock.calls[0][0]).toBe("D:\\code\\app");
  await act(async () => finish(summary({ root_path: "D:\\code\\app" })));
});

test("folders with something in them open; files and empty folders don't; right-click reveals", async () => {
  await scanned();
  h.api.getChildren.mockResolvedValueOnce([node("me", GB, true, 1, "C:\\Users")]);
  fireEvent.click(screen.getByText(/Users/));
  await screen.findByText(/^\s*me$/);
  expect(h.api.getChildren).toHaveBeenLastCalledWith("C:\\Users");
  const crumb = within(screen.getByRole("navigation", { name: "Folder" }));
  expect(crumb.getByRole("button", { name: "Users" })).toBeTruthy();
  fireEvent.click(crumb.getByRole("button", { name: "C:\\" }));
  await screen.findByText(/pagefile\.sys/);
  const calls = h.api.getChildren.mock.calls.length;
  fireEvent.click(screen.getByText(/pagefile\.sys/));
  fireEvent.click(screen.getByText(/Empty/));
  expect(h.api.getChildren.mock.calls.length).toBe(calls);
  fireEvent.contextMenu(screen.getByText(/pagefile\.sys/));
  expect(h.api.openInExplorer).toHaveBeenCalledWith("C:\\pagefile.sys");
});

test("only the newest navigation is shown", async () => {
  await scanned();
  let slow!: (v: NodeView[]) => void;
  h.api.getChildren.mockReturnValueOnce(new Promise((r) => (slow = r)));
  h.api.getChildren.mockResolvedValueOnce([node("fast", 1)]);
  fireEvent.click(screen.getByText(/Users/));
  fireEvent.click(within(screen.getByRole("navigation", { name: "Folder" })).getByRole("button", { name: "C:\\" }));
  await screen.findByText(/fast/);
  await act(async () => slow([node("stale", 1)]));
  expect(screen.queryByText(/stale/)).toBeNull();
});

test("an empty folder says so, and long folders are capped", async () => {
  h.api.getChildren.mockResolvedValueOnce([]);
  render(<ExploreView />);
  await screen.findByRole("button", { name: "C:" });
  fireEvent.click(screen.getByRole("button", { name: "Scan" }));
  expect(await screen.findByText("(empty folder)")).toBeTruthy();

  h.api.getChildren.mockResolvedValueOnce(Array.from({ length: MAX_ROWS + 20 }, (_, i) => node(`f${i}`, 1000 - i, false, 0)));
  fireEvent.click(screen.getByRole("button", { name: "Scan" }));
  expect(await screen.findByText("…and 20 smaller items")).toBeTruthy();
  expect(screen.getAllByRole("listitem")).toHaveLength(MAX_ROWS);
});

test("largest files is the default tab; by type shows categories", async () => {
  await scanned();
  expect(screen.getByRole("tabpanel", { name: "Largest files" }).textContent).toContain("big.iso");
  fireEvent.click(screen.getByRole("tab", { name: "By type" }));
  expect(screen.getByRole("tabpanel", { name: "By type" }).textContent).toContain("Video · 7 files");
});

test("an error stays on screen", async () => {
  h.api.scan.mockRejectedValue("Path does not exist: Z:\\");
  render(<ExploreView />);
  await screen.findByRole("button", { name: "C:" });
  fireEvent.click(screen.getByRole("button", { name: "Scan" }));
  expect((await screen.findByRole("alert")).textContent).toBe("Error: Path does not exist: Z:\\");
  await new Promise((r) => setTimeout(r, 700));
  expect(screen.getByRole("alert")).toBeTruthy();
});

test("exclusion choices are saved and sent", async () => {
  render(<ExploreView />);
  await screen.findByRole("button", { name: "C:" });
  fireEvent.click(screen.getByLabelText("Skip system files & folders"));
  fireEvent.change(screen.getByLabelText("Custom patterns"), { target: { value: "node_modules, *.tmp" } });
  expect(localStorage.getItem("sa.exclude.system")).toBe("0");
  fireEvent.click(screen.getByRole("button", { name: "Scan" }));
  await waitFor(() => expect(h.api.scan).toHaveBeenCalledWith("C:\\", ["node_modules", "*.tmp"]));
});

test("unmounting mid-scan stops listening", async () => {
  h.api.scan.mockReturnValue(new Promise(() => {}));
  const { unmount } = render(<ExploreView />);
  await screen.findByRole("button", { name: "C:" });
  fireEvent.click(screen.getByRole("button", { name: "Scan" }));
  await waitFor(() => expect(h.api.onScanProgress).toHaveBeenCalled());
  await act(async () => {});
  unmount();
  expect(h.unlisten).toHaveBeenCalled();
});
