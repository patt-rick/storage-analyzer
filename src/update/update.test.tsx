import { act, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import type { UpdateInfo, UpdateProgress } from "../api";
import { UpdateBanner } from "./UpdateBanner";
import { UpdateCheck } from "./UpdateCheck";
import { useUpdater, type Updater } from "./useUpdater";

const h = vi.hoisted(() => ({
  api: { updateStatus: vi.fn(), updateCheck: vi.fn(), updateInstall: vi.fn() },
  available: null as null | ((u: UpdateInfo) => void),
  progress: null as null | ((p: UpdateProgress) => void),
}));
vi.mock("../api", () => ({
  api: h.api,
  events: {
    onUpdateAvailable: (cb: (u: UpdateInfo) => void) => {
      h.available = cb;
      return Promise.resolve(() => {});
    },
    onUpdateProgress: (cb: (p: UpdateProgress) => void) => {
      h.progress = cb;
      return Promise.resolve(() => {});
    },
  },
}));

const v111: UpdateInfo = { version: "1.1.1", notes: null };

beforeEach(() => {
  vi.clearAllMocks();
  h.api.updateStatus.mockResolvedValue({ current: "1.1.0", available: null });
});

test("reads the version and what the daily look found, and hears about new ones", async () => {
  h.api.updateStatus.mockResolvedValue({ current: "1.1.0", available: v111 });
  const { result } = renderHook(() => useUpdater());
  await waitFor(() => expect(result.current.current).toBe("1.1.0"));
  expect(result.current.available).toEqual(v111);
  act(() => h.available!({ version: "1.1.2", notes: null }));
  expect(result.current.available?.version).toBe("1.1.2");
});

test("a manual check says up to date, or what it found, or why it failed", async () => {
  const { result } = renderHook(() => useUpdater());
  h.api.updateCheck.mockResolvedValueOnce(null);
  act(() => result.current.check());
  expect(result.current.phase.kind).toBe("checking");
  await waitFor(() => expect(result.current.phase.kind).toBe("upToDate"));

  h.api.updateCheck.mockResolvedValueOnce(v111);
  act(() => result.current.check());
  await waitFor(() => expect(result.current.available).toEqual(v111));

  h.api.updateCheck.mockRejectedValueOnce("offline");
  act(() => result.current.check());
  await waitFor(() => expect(result.current.phase).toEqual({ kind: "error", message: "offline", during: "check" }));
});

test("checks don't overlap; install shows progress and a refusal", async () => {
  const { result } = renderHook(() => useUpdater());
  let finish!: (v: null) => void;
  h.api.updateCheck.mockReturnValueOnce(new Promise((r) => (finish = r)));
  act(() => result.current.check());
  act(() => result.current.check());
  expect(h.api.updateCheck).toHaveBeenCalledTimes(1);
  await act(async () => finish(null));

  h.api.updateInstall.mockReturnValueOnce(new Promise(() => {}));
  act(() => result.current.install());
  await waitFor(() => expect(h.progress).not.toBeNull());
  act(() => h.progress!({ downloaded: 50, total: 200 }));
  expect(result.current.phase).toEqual({ kind: "downloading", pct: 25 });
});

test("a refused install says why", async () => {
  const { result } = renderHook(() => useUpdater());
  h.api.updateInstall.mockRejectedValueOnce("Install the update once the current scan or clean has finished");
  act(() => result.current.install());
  await waitFor(() => expect(result.current.phase.kind).toBe("error"));
});

const updater = (over: Partial<Updater> = {}): Updater => ({
  current: "1.1.0",
  available: v111,
  phase: { kind: "idle" },
  check: vi.fn(),
  install: vi.fn(),
  ...over,
});

test("the banner shows only when there is an update; Install waits while busy", () => {
  const { rerender } = render(<UpdateBanner updater={updater({ available: null })} busy={false} />);
  expect(screen.queryByRole("button", { name: "Install" })).toBeNull();
  const u = updater();
  rerender(<UpdateBanner updater={u} busy={true} />);
  expect(screen.getByText("Sweep 1.1.1 is available")).toBeTruthy();
  expect((screen.getByRole("button", { name: "Install" }) as HTMLButtonElement).disabled).toBe(true);
  rerender(<UpdateBanner updater={u} busy={false} />);
  fireEvent.click(screen.getByRole("button", { name: "Install" }));
  expect(u.install).toHaveBeenCalled();
  rerender(<UpdateBanner updater={updater({ phase: { kind: "downloading", pct: 40 } })} busy={false} />);
  expect(screen.getByText("Updating to 1.1.1 · 40%")).toBeTruthy();
  expect(screen.queryByRole("button")).toBeNull();
  rerender(
    <UpdateBanner
      updater={updater({ phase: { kind: "error", message: "bad signature", during: "install" } })}
      busy={false}
    />,
  );
  expect(screen.getByText("Update failed: bad signature")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
});

test("Settings shows the version and the check's answer", () => {
  const u = updater({ available: null, phase: { kind: "upToDate" } });
  render(<UpdateCheck updater={u} />);
  expect(screen.getByText("Sweep 1.1.0")).toBeTruthy();
  expect(screen.getByText("Sweep is up to date.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));
  expect(u.check).toHaveBeenCalled();
});

test("news that there is no update (a pulled release) clears the banner", async () => {
  h.api.updateStatus.mockResolvedValue({ current: "1.1.0", available: v111 });
  const { result } = renderHook(() => useUpdater());
  await waitFor(() => expect(result.current.available).toEqual(v111));
  act(() => h.available!(null as unknown as UpdateInfo));
  expect(result.current.available).toBeNull();
});

test("Install still works while a check is running", async () => {
  const { result } = renderHook(() => useUpdater());
  h.api.updateCheck.mockReturnValueOnce(new Promise(() => {}));
  h.api.updateInstall.mockReturnValueOnce(new Promise(() => {}));
  act(() => result.current.check());
  act(() => result.current.install());
  expect(h.api.updateInstall).toHaveBeenCalledTimes(1);
});

test("a failed check is said plainly, with the detail on hover", () => {
  render(
    <UpdateCheck
      updater={updater({
        available: null,
        phase: { kind: "error", message: "Could not fetch a valid release JSON", during: "check" },
      })}
    />,
  );
  const line = screen.getByText(/Couldn't check for updates/);
  expect(line.getAttribute("title")).toBe("Could not fetch a valid release JSON");
});
