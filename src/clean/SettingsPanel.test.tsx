import { fireEvent, render, screen } from "@testing-library/react";
import { SettingsPanel } from "./SettingsPanel";

const h = vi.hoisted(() => ({
  api: { getSettings: vi.fn(), setSettings: vi.fn(), listDrives: vi.fn() },
}));
vi.mock("../api", () => ({ api: h.api }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

test("unreadable settings: no editable defaults, no Save, until a retry loads them", async () => {
  h.api.getSettings.mockRejectedValueOnce("Couldn't read settings, try again");
  const onClose = vi.fn();
  render(<SettingsPanel onClose={onClose} />);

  expect(await screen.findByText("Couldn't read settings, try again")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  expect(screen.queryByRole("textbox")).toBeNull();

  h.api.getSettings.mockResolvedValueOnce({
    roots: ["D:\\code"],
    nameExclusions: ["keep_me"],
    pathExclusions: ["D:\\code\\precious"],
    ageDays: 30,
    dryRun: false,
    autostart: true,
    reminderGb: 20,
    recycle: false,
  });
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  const save = await screen.findByRole("button", { name: "Save" });
  expect((screen.getByLabelText(/Never sweep folders named/) as HTMLTextAreaElement).value).toBe("keep_me");
  expect(screen.queryByText("Couldn't read settings, try again")).toBeNull();

  h.api.setSettings.mockResolvedValue(undefined);
  fireEvent.click(save);
  await vi.waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(
    expect.objectContaining({ nameExclusions: ["keep_me"], pathExclusions: ["D:\\code\\precious"] }),
  );
});

test("Save is disabled while Sweep is busy", async () => {
  h.api.getSettings.mockResolvedValueOnce({
    roots: [],
    nameExclusions: [],
    pathExclusions: [],
    ageDays: 30,
    dryRun: false,
    autostart: true,
    reminderGb: 20,
    recycle: false,
  });
  render(<SettingsPanel onClose={vi.fn()} busy />);
  const save = (await screen.findByRole("button", { name: "Save" })) as HTMLButtonElement;
  expect(save.disabled).toBe(true);
  fireEvent.click(save);
  expect(h.api.setSettings).not.toHaveBeenCalled();
});

test("focus is trapped in the settings panel and the page behind is inert", async () => {
  h.api.getSettings.mockResolvedValueOnce({
    roots: [],
    nameExclusions: [],
    pathExclusions: [],
    ageDays: 30,
    dryRun: false,
    autostart: true,
    reminderGb: 20,
    recycle: false,
  });
  render(
    <>
      <button>Rescan</button>
      <SettingsPanel onClose={() => {}} />
    </>,
  );
  const save = await screen.findByRole("button", { name: "Save" });
  expect(screen.getByRole("button", { name: "Rescan" }).closest("[inert]")).not.toBeNull();
  const dialog = screen.getByRole("dialog", { name: "Settings" });
  expect(dialog.contains(document.activeElement)).toBe(true);
  save.focus();
  fireEvent.keyDown(save, { key: "Tab" });
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Add folder…" }));
  fireEvent.keyDown(document.activeElement!, { key: "Tab", shiftKey: true });
  expect(document.activeElement).toBe(save);
});

test("start with Windows and the reminder threshold are saved", async () => {
  h.api.getSettings.mockResolvedValueOnce({
    roots: [],
    nameExclusions: [],
    pathExclusions: [],
    ageDays: 30,
    dryRun: false,
    autostart: true,
    reminderGb: 20,
    recycle: false,
  });
  h.api.setSettings.mockResolvedValue(undefined);
  const onClose = vi.fn();
  render(<SettingsPanel onClose={onClose} />);
  const auto = (await screen.findByLabelText(/Start Sweep in the tray/)) as HTMLInputElement;
  expect(auto.checked).toBe(true);
  fireEvent.click(auto);
  const remind = screen.getByLabelText(/Remind me when/) as HTMLInputElement;
  expect(remind.value).toBe("20");
  fireEvent.change(remind, { target: { value: "35" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(expect.objectContaining({ autostart: false, reminderGb: 35 }));
});

test.each([
  ["0", 1],
  ["", 1],
  ["2.5", 2],
])("a reminder threshold typed as %j is saved as %i GB", async (typed, saved) => {
  h.api.getSettings.mockResolvedValueOnce({
    roots: [],
    nameExclusions: [],
    pathExclusions: [],
    ageDays: 30,
    dryRun: false,
    autostart: true,
    reminderGb: 20,
    recycle: false,
  });
  h.api.setSettings.mockResolvedValue(undefined);
  const onClose = vi.fn();
  render(<SettingsPanel onClose={onClose} />);
  const remind = (await screen.findByLabelText(/Remind me when/)) as HTMLInputElement;
  // The field keeps what is typed (clearing it to type a new number works).
  fireEvent.change(remind, { target: { value: typed } });
  expect(remind.value).toBe(typed);
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(expect.objectContaining({ reminderGb: saved }));
});

test("a huge reminder threshold is capped", async () => {
  h.api.getSettings.mockResolvedValueOnce({
    roots: [],
    nameExclusions: [],
    pathExclusions: [],
    ageDays: 30,
    dryRun: false,
    autostart: true,
    reminderGb: 20,
    recycle: false,
  });
  h.api.setSettings.mockResolvedValue(undefined);
  const onClose = vi.fn();
  render(<SettingsPanel onClose={onClose} />);
  const remind = (await screen.findByLabelText(/Remind me when/)) as HTMLInputElement;
  fireEvent.change(remind, { target: { value: "5000000000" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(expect.objectContaining({ reminderGb: 100000 }));
});

test("saved but autostart unchanged: the panel closes as saved and passes the warning on", async () => {
  h.api.getSettings.mockResolvedValueOnce({
    roots: [],
    nameExclusions: [],
    pathExclusions: [],
    ageDays: 30,
    dryRun: false,
    autostart: true,
    reminderGb: 20,
    recycle: false,
  });
  const msg = "Settings saved, but starting with Windows couldn't be changed: Access is denied.";
  h.api.setSettings.mockRejectedValueOnce(msg);
  const onClose = vi.fn();
  render(<SettingsPanel onClose={onClose} />);
  fireEvent.click(await screen.findByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(onClose).toHaveBeenCalledWith(expect.objectContaining({ autostart: true }), msg);
});

test("a failed save keeps the panel open with the error", async () => {
  h.api.getSettings.mockResolvedValueOnce({
    roots: [],
    nameExclusions: [],
    pathExclusions: [],
    ageDays: 30,
    dryRun: false,
    autostart: true,
    reminderGb: 20,
    recycle: false,
  });
  h.api.setSettings.mockRejectedValueOnce("Disk full");
  const onClose = vi.fn();
  render(<SettingsPanel onClose={onClose} />);
  fireEvent.click(await screen.findByRole("button", { name: "Save" }));
  expect(await screen.findByText("Disk full")).toBeTruthy();
  expect(onClose).not.toHaveBeenCalled();
});

test("Recycle Bin mode is a setting, off by default", async () => {
  h.api.getSettings.mockResolvedValueOnce({
    roots: [],
    nameExclusions: [],
    pathExclusions: [],
    ageDays: 30,
    dryRun: false,
    autostart: true,
    reminderGb: 20,
    recycle: false,
  });
  h.api.setSettings.mockResolvedValue(undefined);
  const onClose = vi.fn();
  render(<SettingsPanel onClose={onClose} />);
  const box = (await screen.findByLabelText(/Move to the Recycle Bin/)) as HTMLInputElement;
  expect(box.checked).toBe(false);
  fireEvent.click(box);
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(h.api.setSettings).toHaveBeenCalledWith(expect.objectContaining({ recycle: true }));
});
