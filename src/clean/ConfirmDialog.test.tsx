import { render, screen, fireEvent } from "@testing-library/react";
import { ConfirmDialog } from "./ConfirmDialog";
import { cacheCand, cand } from "./testData";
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

test("focus is trapped in the dialog and the page behind is inert", () => {
  render(
    <>
      <button>Rescan</button>
      <ConfirmDialog items={items} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />
    </>,
  );
  const outside = screen.getByRole("button", { name: "Rescan" });
  expect(outside.closest("[inert]")).not.toBeNull();
  expect(screen.getByRole("dialog").closest("[inert]")).toBeNull();

  const cancel = screen.getByRole("button", { name: "Cancel" });
  const del = screen.getByRole("button", { name: "Delete permanently" });
  del.focus();
  fireEvent.keyDown(del, { key: "Tab" });
  expect(document.activeElement).toBe(cancel);
  fireEvent.keyDown(cancel, { key: "Tab", shiftKey: true });
  expect(document.activeElement).toBe(del);
  outside.focus();
  fireEvent.keyDown(document.activeElement!, { key: "Tab" });
  expect(screen.getByRole("dialog").contains(document.activeElement)).toBe(true);
});

test("closing the dialog makes the page usable again", () => {
  const { rerender } = render(
    <>
      <button>Rescan</button>
      <ConfirmDialog items={items} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />
    </>,
  );
  rerender(<button>Rescan</button>);
  expect(screen.getByRole("button", { name: "Rescan" }).closest("[inert]")).toBeNull();
});

test("the window titlebar stays usable while the dialog is open", () => {
  render(
    <div>
      <div data-modal-exempt>
        <button>Minimize</button>
      </div>
      <main>
        <button>Rescan</button>
      </main>
      <ConfirmDialog items={items} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />
    </div>,
  );
  expect(screen.getByRole("button", { name: "Minimize" }).closest("[inert]")).toBeNull();
  expect(screen.getByRole("button", { name: "Rescan" }).closest("[inert]")).not.toBeNull();
});

test("closing returns focus to the opener, or to the page if the opener is disabled", () => {
  const Page = ({ open, disabled }: { open: boolean; disabled: boolean }) => (
    <main tabIndex={-1}>
      <button disabled={disabled}>Reclaim</button>
      {open && <ConfirmDialog items={items} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />}
    </main>
  );
  const { rerender } = render(<Page open={false} disabled={false} />);
  const opener = screen.getByRole("button", { name: "Reclaim" });
  opener.focus();
  rerender(<Page open disabled={false} />);
  rerender(<Page open={false} disabled={false} />);
  expect(document.activeElement).toBe(opener);

  opener.focus();
  rerender(<Page open disabled={false} />);
  rerender(<Page open={false} disabled />);
  expect(document.activeElement).toBe(document.querySelector("main"));
});

test("caches change the wording and say how they are cleaned", () => {
  const mixed = [...items, cacheCand({ id: "cache:npm", size: 1_000_000 })];
  render(<ConfirmDialog items={mixed} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByText(/4 items will be permanently deleted/)).toBeTruthy();
  expect(screen.getByText(/cleaned with their own tool/)).toBeTruthy();
  expect(screen.getByText(`Global caches: 1 · ${humanSize(1_000_000)}`)).toBeTruthy();
});

test("no cache sentence when only project folders are selected", () => {
  render(<ConfirmDialog items={items} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.queryByText(/cleaned with their own tool/)).toBeNull();
});

test("the cache sentence spells out the fallback", () => {
  render(<ConfirmDialog items={[cacheCand({ id: "cache:npm" })]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByText(/If the tool isn't installed, the folder is deleted instead \(never the pnpm store\)/)).toBeTruthy();
  expect(screen.getByText(/Cargo and Gradle caches are deleted/)).toBeTruthy();
});

test("a pnpm store says it is only pruned", () => {
  const pnpm = cacheCand({ id: "cache:pnpm" });
  const { unmount } = render(<ConfirmDialog items={[pnpm]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByText(/only pruned: it frees what no project uses/)).toBeTruthy();
  unmount();
  render(<ConfirmDialog items={[cacheCand({ id: "cache:npm" })]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.queryByText(/only pruned/)).toBeNull();
});

test("no pnpm sentence on a dry run", () => {
  render(<ConfirmDialog items={[cacheCand({ id: "cache:pnpm" })]} dryRun onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.queryByText(/only pruned/)).toBeNull();
});

test("the dialog is described by its explanatory paragraphs", () => {
  render(<ConfirmDialog items={[cacheCand({ id: "cache:pnpm" })]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  const dialog = screen.getByRole("dialog");
  const ids = (dialog.getAttribute("aria-describedby") ?? "").split(" ").filter(Boolean);
  expect(ids.length).toBe(3);
  const text = ids.map((id) => document.getElementById(id)?.textContent ?? "").join(" ");
  expect(text).toContain("permanently deleted");
  expect(text).toContain("own tool");
  expect(text).toContain("only pruned");
});
