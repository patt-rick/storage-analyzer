import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { Settings } from "../api";
import { SettingsPage } from "./SettingsPage";

const h = vi.hoisted(() => ({
  api: { getSettings: vi.fn(), setSettings: vi.fn(), listDrives: vi.fn() },
}));
vi.mock("../api", () => ({ api: h.api }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

const settings = (over: Partial<Settings> = {}): Settings => ({
  roots: [],
  nameExclusions: [],
  pathExclusions: [],
  ageDays: 30,
  dryRun: false,
  autostart: true,
  reminderGb: 20,
  recycle: false,
  autoUpdate: true,
  ...over,
});

beforeEach(() => {
  vi.clearAllMocks();
  h.api.setSettings.mockResolvedValue(undefined);
});

const page = (over: Partial<Parameters<typeof SettingsPage>[0]> = {}) => {
  const onSaved = vi.fn();
  const r = render(<SettingsPage active busy={false} onSaved={onSaved} {...over} />);
  return { onSaved, ...r };
};
const sw = (name: RegExp) => screen.getByRole("switch", { name });

test("unreadable settings: no editable defaults until a retry loads them", async () => {
  h.api.getSettings.mockRejectedValueOnce("Couldn't read settings, try again");
  const { onSaved } = page();
  expect(await screen.findByText(/Couldn't read settings, try again/)).toBeTruthy();
  expect(screen.queryByRole("textbox")).toBeNull();

  h.api.getSettings.mockResolvedValue(
    settings({ roots: ["D:\\code"], nameExclusions: ["keep_me"], pathExclusions: ["D:\\code\\precious"] }),
  );
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  const names = (await screen.findByLabelText(/Never sweep folders named/)) as HTMLTextAreaElement;
  expect(names.value).toBe("keep_me");
  fireEvent.click(sw(/^Dry run/));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(
    expect.objectContaining({ dryRun: true, nameExclusions: ["keep_me"], pathExclusions: ["D:\\code\\precious"] }),
  );
});

test("the Save bar shows only while something differs; Discard puts it back", async () => {
  h.api.getSettings.mockResolvedValue(settings());
  page();
  const toggle = await waitFor(() => sw(/Move to the Recycle Bin/));
  expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull();
  fireEvent.click(toggle);
  expect(toggle.getAttribute("aria-checked")).toBe("true");
  expect(screen.getByRole("region", { name: "Unsaved changes" })).toBeTruthy();
  fireEvent.click(toggle); // back to what's saved
  expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull();
  fireEvent.click(toggle);
  fireEvent.click(screen.getByRole("button", { name: "Discard" }));
  expect(sw(/Move to the Recycle Bin/).getAttribute("aria-checked")).toBe("false");
  expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull();
});

test("Save waits while a scan or clean runs", async () => {
  h.api.getSettings.mockResolvedValue(settings());
  page({ busy: true });
  fireEvent.click(await waitFor(() => sw(/^Dry run/)));
  const save = screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
  expect(save.disabled).toBe(true);
  expect(screen.getByText(/Saving waits until the scan or clean finishes/)).toBeTruthy();
  fireEvent.click(save);
  expect(h.api.setSettings).not.toHaveBeenCalled();
});

test("an exclusion added elsewhere while editing is kept on Save", async () => {
  h.api.getSettings.mockResolvedValueOnce(settings({ pathExclusions: ["C:\\old"] }));
  const { onSaved } = page();
  const paths = (await screen.findByLabelText(/Never sweep anything under/)) as HTMLTextAreaElement;
  fireEvent.change(paths, { target: { value: "C:\\old\nC:\\typed" } });
  // Meanwhile "Never sweep this" added one from the Clean page.
  h.api.getSettings.mockResolvedValueOnce(settings({ pathExclusions: ["C:\\old", "C:\\from-menu"] }));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(
    expect.objectContaining({ pathExclusions: ["C:\\old", "C:\\typed", "C:\\from-menu"] }),
  );
});

test("an exclusion removed here on purpose stays removed", async () => {
  h.api.getSettings.mockResolvedValue(settings({ pathExclusions: ["C:\\a", "C:\\b"] }));
  const { onSaved } = page();
  const paths = (await screen.findByLabelText(/Never sweep anything under/)) as HTMLTextAreaElement;
  fireEvent.change(paths, { target: { value: "C:\\a" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(expect.objectContaining({ pathExclusions: ["C:\\a"] }));
});

test("start with Windows and the reminder threshold are saved", async () => {
  h.api.getSettings.mockResolvedValue(settings());
  const { onSaved } = page();
  const auto = await waitFor(() => sw(/Start Sweep in the tray/));
  expect(auto.getAttribute("aria-checked")).toBe("true");
  fireEvent.click(auto);
  const remind = screen.getByLabelText(/Remind me when/) as HTMLInputElement;
  expect(remind.value).toBe("20");
  fireEvent.change(remind, { target: { value: "35" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(expect.objectContaining({ autostart: false, reminderGb: 35 }));
});

test.each([
  ["0", 1],
  ["", 1],
  ["2.5", 2],
  ["5000000000", 100000],
])("a reminder threshold typed as %j is saved as %i GB", async (typed, saved) => {
  h.api.getSettings.mockResolvedValue(settings({ reminderGb: 7 }));
  const { onSaved } = page();
  const remind = (await screen.findByLabelText(/Remind me when/)) as HTMLInputElement;
  // The field keeps what is typed (clearing it to type a new number works).
  fireEvent.change(remind, { target: { value: typed } });
  expect(remind.value).toBe(typed);
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(expect.objectContaining({ reminderGb: saved }));
});

test("saved but autostart unchanged: counted as saved, the warning shown and passed on", async () => {
  h.api.getSettings.mockResolvedValue(settings());
  const msg = "Settings saved, but starting with Windows couldn't be changed: Access is denied.";
  h.api.setSettings.mockRejectedValueOnce(msg);
  const { onSaved } = page();
  fireEvent.click(await waitFor(() => sw(/Start Sweep in the tray/)));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onSaved).toHaveBeenCalledWith(expect.objectContaining({ autostart: false }), msg));
  expect(screen.getByRole("status").textContent).toBe(msg);
  expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull();
});

test("a failed save keeps the edits and shows the error", async () => {
  h.api.getSettings.mockResolvedValue(settings());
  h.api.setSettings.mockRejectedValueOnce("Disk full");
  const { onSaved } = page();
  fireEvent.click(await waitFor(() => sw(/^Dry run/)));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Disk full")).toBeTruthy();
  expect(onSaved).not.toHaveBeenCalled();
  expect(screen.getByRole("region", { name: "Unsaved changes" })).toBeTruthy();
});

test("Recycle Bin mode is a setting, off by default", async () => {
  h.api.getSettings.mockResolvedValue(settings());
  const { onSaved } = page();
  const box = await waitFor(() => sw(/Move to the Recycle Bin/));
  expect(box.getAttribute("aria-checked")).toBe("false");
  fireEvent.click(box);
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(expect.objectContaining({ recycle: true }));
});

test("shown again: re-read unless there are unsaved edits", async () => {
  h.api.getSettings.mockResolvedValue(settings());
  const { rerender } = page({ active: false });
  expect(h.api.getSettings).not.toHaveBeenCalled();
  rerender(<SettingsPage active busy={false} onSaved={vi.fn()} />);
  await waitFor(() => expect(h.api.getSettings).toHaveBeenCalledTimes(1));
  fireEvent.click(await waitFor(() => sw(/^Dry run/)));
  rerender(<SettingsPage active={false} busy={false} onSaved={vi.fn()} />);
  rerender(<SettingsPage active busy={false} onSaved={vi.fn()} />);
  expect(h.api.getSettings).toHaveBeenCalledTimes(1);
  expect(sw(/^Dry run/).getAttribute("aria-checked")).toBe("true");
});

test("nothing can be edited or discarded while a save runs", async () => {
  h.api.getSettings.mockResolvedValue(settings());
  let finish!: () => void;
  h.api.setSettings.mockReturnValueOnce(new Promise<void>((r) => (finish = r)));
  const { onSaved } = page();
  fireEvent.click(await waitFor(() => sw(/^Dry run/)));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(h.api.setSettings).toHaveBeenCalled());
  expect(screen.getByLabelText(/Never sweep anything under/).matches(":disabled")).toBe(true);
  expect((screen.getByRole("button", { name: "Discard" }) as HTMLButtonElement).disabled).toBe(true);
  finish();
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(screen.getByLabelText(/Never sweep anything under/).matches(":disabled")).toBe(false);
});

test("the age field can be cleared to type a new number", async () => {
  h.api.getSettings.mockResolvedValue(settings({ ageDays: 30 }));
  const { onSaved } = page();
  const age = (await screen.findByLabelText(/Pre-tick projects untouched/)) as HTMLInputElement;
  fireEvent.change(age, { target: { value: "" } });
  expect(age.value).toBe("");
  fireEvent.change(age, { target: { value: "45" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(expect.objectContaining({ ageDays: 45 }));
});

test("a read that lands after editing began doesn't wipe the edits", async () => {
  h.api.getSettings.mockResolvedValueOnce(settings());
  const { rerender } = page({ active: true });
  await waitFor(() => sw(/^Dry run/));
  let late!: (s: Settings) => void;
  h.api.getSettings.mockReturnValueOnce(new Promise((r) => (late = r)));
  rerender(<SettingsPage active={false} busy={false} onSaved={vi.fn()} />);
  rerender(<SettingsPage active busy={false} onSaved={vi.fn()} />);
  fireEvent.click(sw(/^Dry run/));
  late(settings({ recycle: true }));
  await waitFor(() => expect(sw(/^Dry run/).getAttribute("aria-checked")).toBe("true"));
  expect(sw(/Move to the Recycle Bin/).getAttribute("aria-checked")).toBe("false");
});

test("unsaved edits are reported, and cleared by Discard", async () => {
  h.api.getSettings.mockResolvedValue(settings());
  const onDirty = vi.fn();
  page({ onDirty });
  fireEvent.click(await waitFor(() => sw(/^Dry run/)));
  expect(onDirty).toHaveBeenLastCalledWith(true);
  fireEvent.click(screen.getByRole("button", { name: "Discard" }));
  expect(onDirty).toHaveBeenLastCalledWith(false);
});

test("clicking a switch's label toggles it", async () => {
  h.api.getSettings.mockResolvedValue(settings());
  page();
  await waitFor(() => sw(/^Dry run/));
  fireEvent.click(screen.getByText("Dry run"));
  expect(sw(/^Dry run/).getAttribute("aria-checked")).toBe("true");
});
