import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { App } from "./App";

const h = vi.hoisted(() => ({ rescan: null as null | (() => void) }));
vi.mock("./api", () => ({
  events: {
    onRescanRequested: (cb: () => void) => {
      h.rescan = cb;
      return Promise.resolve(() => {});
    },
  },
}));
vi.mock("./components/Titlebar", () => ({ Titlebar: () => <div /> }));
vi.mock("./clean/CleanView", () => ({ CleanView: () => <div>clean view</div> }));
vi.mock("./explore/ExploreView", () => ({ ExploreView: () => <div>explore view</div> }));

test("Clean is the default tab; Explore is one click away and both stay mounted", () => {
  render(<App />);
  const clean = screen.getByRole("tab", { name: "Clean" });
  expect(clean.getAttribute("aria-selected")).toBe("true");
  expect(screen.getByText("clean view")).toBeTruthy();
  fireEvent.click(screen.getByRole("tab", { name: "Explore" }));
  expect(screen.getByRole("tab", { name: "Explore" }).getAttribute("aria-selected")).toBe("true");
  expect((screen.getByText("explore view").closest("main") as HTMLElement).hidden).toBe(false);
  expect((screen.getByText("clean view").closest("main") as HTMLElement).hidden).toBe(true);
});

test("Rescan now from the tray brings the Clean tab back", async () => {
  render(<App />);
  fireEvent.click(screen.getByRole("tab", { name: "Explore" }));
  await waitFor(() => expect(h.rescan).not.toBeNull());
  act(() => h.rescan!());
  expect(screen.getByRole("tab", { name: "Clean" }).getAttribute("aria-selected")).toBe("true");
});
