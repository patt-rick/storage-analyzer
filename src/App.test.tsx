import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { App } from "./App";
import { humanSize } from "./format";

const h = vi.hoisted(() => ({
  rescan: null as null | (() => void),
  clean: null as null | Record<string, (...a: never[]) => void>,
  settingsProps: null as null | { busy: boolean; onSaved: () => void },
  historyProps: null as null | { rev: number; onFreed?: (n: number) => void },
  cleanProps: null as null | { settingsRev: number },
}));
vi.mock("./api", () => ({
  events: {
    onRescanRequested: (cb: () => void) => {
      h.rescan = cb;
      return Promise.resolve(() => {});
    },
  },
}));
vi.mock("./components/Titlebar", () => ({ Titlebar: () => <div /> }));
vi.mock("./update/useUpdater", () => ({
  useUpdater: () => ({ current: "1.1.0", available: null, phase: { kind: "idle" }, check: () => {}, install: () => {} }),
}));
vi.mock("./clean/CleanView", () => ({
  CleanView: (p: { settingsRev: number; onStatus: (s: object) => void; onCleaned: () => void }) => {
    h.cleanProps = p;
    h.clean = { onStatus: p.onStatus as never, onCleaned: p.onCleaned as never };
    return <div>clean view</div>;
  },
}));
vi.mock("./explore/ExploreView", () => ({ ExploreView: () => <div>explore view</div> }));
vi.mock("./history/HistoryPage", () => ({
  HistoryPage: (p: { rev: number; onFreed?: (n: number) => void }) => {
    h.historyProps = p;
    return <div>history page</div>;
  },
}));
vi.mock("./settings/SettingsPage", () => ({
  SettingsPage: (p: { busy: boolean; onSaved: () => void }) => {
    h.settingsProps = p;
    return <div>settings page</div>;
  },
}));

const nav = () => within(screen.getByRole("navigation", { name: "Sweep" }));
const shown = (text: string) => !(screen.getByText(text).closest("main") as HTMLElement).hidden;

test("Clean is the default page; every page is one click away and all stay mounted", () => {
  render(<App />);
  expect(nav().getByRole("button", { name: "Clean" }).getAttribute("aria-current")).toBe("page");
  expect(shown("clean view")).toBe(true);
  for (const [name, text] of [
    ["Explore", "explore view"],
    ["History", "history page"],
    ["Settings", "settings page"],
  ]) {
    fireEvent.click(nav().getByRole("button", { name }));
    expect(nav().getByRole("button", { name }).getAttribute("aria-current")).toBe("page");
    expect(shown(text)).toBe(true);
    expect(shown("clean view")).toBe(false);
  }
});

test("Rescan now from the tray brings the Clean page back", async () => {
  render(<App />);
  fireEvent.click(nav().getByRole("button", { name: "Settings" }));
  await waitFor(() => expect(h.rescan).not.toBeNull());
  act(() => h.rescan!());
  expect(nav().getByRole("button", { name: "Clean" }).getAttribute("aria-current")).toBe("page");
});

test("the sidebar shows what Clean can reclaim and what History freed", () => {
  render(<App />);
  act(() => (h.clean!.onStatus as unknown as (s: object) => void)({ reclaimable: 2048, busy: false }));
  act(() => h.historyProps!.onFreed!(4096));
  expect(nav().getByRole("button", { name: "Clean" }).textContent).toContain(humanSize(2048));
  expect(nav().getByRole("button", { name: "History" }).textContent).toContain(`${humanSize(4096)} freed`);
});

test("Settings waits while Clean is busy; a save reloads Clean; a clean refreshes History", () => {
  render(<App />);
  act(() => (h.clean!.onStatus as unknown as (s: object) => void)({ reclaimable: 0, busy: true }));
  expect(h.settingsProps!.busy).toBe(true);
  expect(h.cleanProps!.settingsRev).toBe(0);
  act(() => h.settingsProps!.onSaved());
  expect(h.cleanProps!.settingsRev).toBe(1);
  const before = h.historyProps!.rev;
  act(() => (h.clean!.onCleaned as unknown as () => void)());
  expect(h.historyProps!.rev).toBe(before + 1);
});

test("sidebar hints are read as the nav item's description", () => {
  render(<App />);
  act(() => (h.clean!.onStatus as unknown as (s: object) => void)({ reclaimable: 2048, busy: false }));
  const clean = nav().getByRole("button", { name: "Clean" });
  const desc = document.getElementById(clean.getAttribute("aria-describedby")!);
  expect(desc?.textContent).toBe(humanSize(2048));
});
