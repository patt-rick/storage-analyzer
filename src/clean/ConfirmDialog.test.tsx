import { render, screen, fireEvent } from "@testing-library/react";
import { ConfirmDialog } from "./ConfirmDialog";
import { cand } from "./testData";
import { humanSize } from "../format";

const items = [
  cand({ id: "a", folder: "node_modules", size: 3_000_000 }),
  cand({ id: "b", folder: "node_modules", size: 1_000_000 }),
  cand({ id: "c", folder: "target", size: 6_000_000 }),
];

test("shows total, count and per-kind breakdown", () => {
  render(<ConfirmDialog items={items} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByRole("heading").textContent).toContain(humanSize(10_000_000));
  expect(screen.getByText(/3 folders will be permanently deleted/)).toBeTruthy();
  expect(screen.getByText(`target: 1 · ${humanSize(6_000_000)}`)).toBeTruthy();
  expect(screen.getByText(`node_modules: 2 · ${humanSize(4_000_000)}`)).toBeTruthy();
});

test("dry run wording and confirm callback", () => {
  const ok = vi.fn();
  render(<ConfirmDialog items={items} dryRun onConfirm={ok} onCancel={() => {}} />);
  expect(screen.getByText(/nothing will be deleted/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Run dry run" }));
  expect(ok).toHaveBeenCalled();
});

test("focus starts on Cancel and Escape cancels", () => {
  const cancel = vi.fn();
  render(<ConfirmDialog items={items} dryRun={false} onConfirm={() => {}} onCancel={cancel} />);
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.getByRole("dialog", { name: /^Reclaim/ }).getAttribute("aria-modal")).toBe("true");
  fireEvent.keyDown(window, { key: "Escape" });
  expect(cancel).toHaveBeenCalled();
});

test("nothing to confirm: the confirm button is disabled", () => {
  render(<ConfirmDialog items={[]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect((screen.getByRole("button", { name: "Delete permanently" }) as HTMLButtonElement).disabled).toBe(true);
});

test("unmeasured items are called out in the heading", () => {
  render(
    <ConfirmDialog
      items={[...items, cand({ id: "d", size: null })]}
      dryRun={false}
      onConfirm={() => {}}
      onCancel={() => {}}
    />,
  );
  expect(screen.getByRole("heading").textContent).toContain("(1 not yet measured)");
});
