import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { HistoryEntry, HistoryPage as Log } from "../api";
import { humanSize } from "../format";
import { HistoryPage } from "./HistoryPage";

const h = vi.hoisted(() => ({ api: { getHistory: vi.fn() } }));
vi.mock("../api", () => ({ api: h.api }));

const log = (entries: HistoryEntry[], over: Partial<Log> = {}): Log => ({
  entries,
  skipped: 0,
  truncated: false,
  freed: 0,
  binned: 0,
  ...over,
});
const now = Math.floor(Date.now() / 1000);

beforeEach(() => vi.clearAllMocks());

test("an empty log says so", async () => {
  h.api.getHistory.mockResolvedValue(log([]));
  render(<HistoryPage active rev={0} />);
  expect(await screen.findByText(/No cleans yet\. What Sweep removes/)).toBeTruthy();
});

test("shows the totals the backend counted and reports the freed total", async () => {
  h.api.getHistory.mockResolvedValue(
    log(
      [{ at: now, path: "C:\\a\\node_modules", outcome: { status: "freed", bytes: 5000 }, dryRun: false, run: "r" }],
      {
        freed: 9000,
        binned: 3000,
      },
    ),
  );
  const onFreed = vi.fn();
  render(<HistoryPage active rev={0} onFreed={onFreed} />);
  expect((await screen.findByTestId("freed-total")).textContent).toBe(humanSize(9000));
  expect(screen.getByText(humanSize(3000))).toBeTruthy();
  expect(onFreed).toHaveBeenCalledWith(9000);
});

test("a clean opens to show its items; a failure says why", async () => {
  h.api.getHistory.mockResolvedValue(
    log([
      {
        at: now,
        path: "C:\\a\\target",
        outcome: { status: "failed", reason: "a file is in use" },
        dryRun: false,
        run: "r",
      },
      { at: now, path: "C:\\a\\node_modules", outcome: { status: "freed", bytes: 5000 }, dryRun: false, run: "r" },
    ]),
  );
  render(<HistoryPage active rev={0} />);
  const row = await screen.findByRole("button", { name: /2 items/ });
  expect(row.textContent).toContain("1 failed");
  expect(screen.queryByText("C:\\a\\target")).toBeNull();
  fireEvent.click(row);
  expect(row.getAttribute("aria-expanded")).toBe("true");
  expect(screen.getByText("C:\\a\\target")).toBeTruthy();
  expect(screen.getByText("failed: a file is in use")).toBeTruthy();
});

test("a dry run says what it would free and isn't counted as a clean", async () => {
  h.api.getHistory.mockResolvedValue(
    log([{ at: now, path: "C:\\a\\dist", outcome: { status: "dryRun", bytes: 7000 }, dryRun: true, run: "d" }]),
  );
  render(<HistoryPage active rev={0} />);
  expect(await screen.findByText(`would free ${humanSize(7000)}`)).toBeTruthy();
  expect(screen.getByText("No cleans yet")).toBeTruthy();
});

test("reads again after a clean (rev) and when shown again", async () => {
  h.api.getHistory.mockResolvedValue(log([]));
  const { rerender } = render(<HistoryPage active={false} rev={0} />);
  await waitFor(() => expect(h.api.getHistory).toHaveBeenCalledTimes(1));
  rerender(<HistoryPage active={false} rev={1} />);
  await waitFor(() => expect(h.api.getHistory).toHaveBeenCalledTimes(2));
  rerender(<HistoryPage active rev={1} />);
  await waitFor(() => expect(h.api.getHistory).toHaveBeenCalledTimes(3));
});

test("a read error offers Retry", async () => {
  h.api.getHistory.mockRejectedValueOnce("disk gone").mockResolvedValue(log([]));
  render(<HistoryPage active rev={0} />);
  expect((await screen.findByRole("alert")).textContent).toContain("disk gone");
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
});

test("a clean that removed nothing doesn't say 'deleted'", async () => {
  h.api.getHistory.mockResolvedValue(
    log([{ at: now, path: "C:\\a\\target", outcome: { status: "failed", reason: "in use" }, dryRun: false, run: "r" }]),
  );
  render(<HistoryPage active rev={0} />);
  const row = await screen.findByRole("button", { name: /1 item/ });
  expect(row.textContent).toContain("nothing removed");
  expect(row.textContent).not.toContain("deleted");
});

test("a clean that deleted only empty folders still says 'deleted'", async () => {
  h.api.getHistory.mockResolvedValue(
    log([{ at: now, path: "C:\\a\\dist", outcome: { status: "freed", bytes: 0 }, dryRun: false, run: "r" }]),
  );
  render(<HistoryPage active rev={0} />);
  expect((await screen.findByRole("button", { name: /1 item/ })).textContent).toContain("deleted");
});

test("a truncated log of one huge clean still lists it", async () => {
  h.api.getHistory.mockResolvedValue(
    log([{ at: now, path: "C:\\a\\dist", outcome: { status: "freed", bytes: 5 }, dryRun: false, run: "r" }], {
      truncated: true,
    }),
  );
  render(<HistoryPage active rev={0} />);
  expect(await screen.findByRole("button", { name: /1 item/ })).toBeTruthy();
});

test("when older lines were left out, the cut-short oldest clean isn't listed and the page says so", async () => {
  h.api.getHistory.mockResolvedValue(
    log(
      [
        { at: now, path: "C:\\new", outcome: { status: "freed", bytes: 1 }, dryRun: false, run: "new" },
        { at: now - 900, path: "C:\\old", outcome: { status: "freed", bytes: 1 }, dryRun: false, run: "old" },
      ],
      { truncated: true },
    ),
  );
  render(<HistoryPage active rev={0} />);
  expect(await screen.findByText(/Older cleans aren't listed/)).toBeTruthy();
  expect(screen.getAllByRole("button", { name: /item/ })).toHaveLength(1);
});
