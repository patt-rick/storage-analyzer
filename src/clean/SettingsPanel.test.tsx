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
