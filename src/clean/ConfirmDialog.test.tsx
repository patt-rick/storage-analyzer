import { render, screen, fireEvent } from "@testing-library/react";
import { ConfirmDialog } from "./ConfirmDialog";
import { androidCand, cacheCand, cand, dockerCand } from "./testData";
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

test("the second sentence agrees with the count", () => {
  const { unmount } = render(<ConfirmDialog items={items} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByText(/They can be rebuilt, but not restored\./)).toBeTruthy();
  unmount();
  render(<ConfirmDialog items={[items[0]]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByText(/1 folder will be permanently deleted\. It can be rebuilt, but not restored\./)).toBeTruthy();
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
  expect(screen.getByRole("dialog", { name: /^Delete/ }).getAttribute("aria-modal")).toBe("true");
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
  render(
    <ConfirmDialog items={[cacheCand({ id: "cache:npm" })]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />,
  );
  expect(
    screen.getByText(/If the tool isn't installed, the folder is deleted instead \(never the pnpm store\)/),
  ).toBeTruthy();
});

const gradle = cacheCand({ id: "cache:gradle", folder: "Gradle caches", size: 3_000_000_000 });
const cargo = cacheCand({ id: "cache:cargo-registry-src", folder: "Cargo registry sources", size: 2_000_000 });
const npm = cacheCand({ id: "cache:npm", folder: "npm cache", size: 1_000_000 });

test("each selected cache is named with its size under the caches line", () => {
  render(<ConfirmDialog items={[...items, npm, gradle]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByText(`Global caches: 2 · ${humanSize(3_001_000_000)}`)).toBeTruthy();
  const named = screen.getAllByRole("listitem").map((li) => li.textContent);
  expect(named).toContain(`Gradle caches · ${humanSize(3_000_000_000)}`);
  expect(named).toContain(`npm cache · ${humanSize(1_000_000)}`);
  expect(named.indexOf(`Gradle caches · ${humanSize(3_000_000_000)}`)).toBeLessThan(
    named.indexOf(`npm cache · ${humanSize(1_000_000)}`),
  );
});

test("an unmeasured cache is named as not yet measured", () => {
  render(<ConfirmDialog items={[{ ...npm, size: null }]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByText("npm cache · not yet measured")).toBeTruthy();
});

test("the caches are named on a dry run too", () => {
  render(<ConfirmDialog items={[gradle]} dryRun onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByText(`Gradle caches · ${humanSize(3_000_000_000)}`)).toBeTruthy();
});

test("only Cargo or Gradle caches: they are deleted, no tool sentence", () => {
  render(<ConfirmDialog items={[cargo, gradle]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByText(/Cargo and Gradle caches are deleted/)).toBeTruthy();
  expect(screen.queryByText(/own tool/)).toBeNull();
});

test("only tool-cleaned caches: no Cargo and Gradle sentence", () => {
  render(<ConfirmDialog items={[npm]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByText(/own tool/)).toBeTruthy();
  expect(screen.queryByText(/Cargo and Gradle/)).toBeNull();
});

test("both kinds of cache: both sentences, and both describe the dialog", () => {
  render(<ConfirmDialog items={[npm, gradle]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  const ids = (screen.getByRole("dialog").getAttribute("aria-describedby") ?? "").split(" ").filter(Boolean);
  const text = ids.map((id) => document.getElementById(id)?.textContent ?? "").join(" ");
  expect(text).toContain("own tool");
  expect(text).toContain("Cargo and Gradle caches are deleted");
});

test("a pnpm store says it is only pruned", () => {
  const pnpm = cacheCand({ id: "cache:pnpm" });
  const { unmount } = render(<ConfirmDialog items={[pnpm]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByText(/only pruned: it frees what no project uses/)).toBeTruthy();
  unmount();
  render(
    <ConfirmDialog items={[cacheCand({ id: "cache:npm" })]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />,
  );
  expect(screen.queryByText(/only pruned/)).toBeNull();
});

test("no pnpm sentence on a dry run", () => {
  render(<ConfirmDialog items={[cacheCand({ id: "cache:pnpm" })]} dryRun onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.queryByText(/only pruned/)).toBeNull();
});

test("the dialog is described by its explanatory paragraphs", () => {
  render(
    <ConfirmDialog items={[cacheCand({ id: "cache:pnpm" })]} dryRun={false} onConfirm={() => {}} onCancel={() => {}} />,
  );
  const dialog = screen.getByRole("dialog");
  const ids = (dialog.getAttribute("aria-describedby") ?? "").split(" ").filter(Boolean);
  expect(ids.length).toBe(3);
  const text = ids.map((id) => document.getElementById(id)?.textContent ?? "").join(" ");
  expect(text).toContain("permanently deleted");
  expect(text).toContain("own tool");
  expect(text).toContain("only pruned");
});

test("Docker items are listed with what goes and how", () => {
  render(
    <ConfirmDialog
      items={[
        dockerCand({ id: "docker:container:abc", folder: "demo-mysql", size: 1000 }),
        dockerCand({
          id: "docker:unused-images",
          folder: "Unused tagged images",
          size: 2000,
          docker: {
            context: "desktop-linux",
            endpoint: "npipe:////./pipe/x",
            items: [
              { id: "sha256:1", labels: ["node:24-alpine"] },
              { id: "sha256:2", labels: ["app:v1", "app:latest"] },
            ],
          },
        }),
        dockerCand({
          id: "docker:dangling-images",
          folder: "Dangling images",
          size: 3000,
          docker: {
            context: "desktop-linux",
            endpoint: "npipe:////./pipe/x",
            items: [{ id: "sha256:3", labels: ["333333333333"] }],
          },
        }),
      ]}
      dryRun={false}
      onConfirm={() => {}}
      onCancel={() => {}}
    />,
  );
  const dialog = screen.getByRole("dialog");
  expect(screen.getByText(`demo-mysql · ${humanSize(1000)}`)).toBeTruthy();
  expect(screen.getByText("node:24-alpine")).toBeTruthy();
  expect(screen.getByText("app:v1, app:latest")).toBeTruthy();
  expect(screen.getByText("333333333333")).toBeTruthy();
  expect(dialog.getAttribute("aria-describedby")!.split(" ").length).toBe(2);
  expect(dialog.textContent).toContain("stopped containers first, then exactly the images listed here");
  expect(dialog.textContent).toContain("its volumes stay");
  expect(dialog.textContent).toContain("shrinks only after it is compacted");
});

test("a dry run doesn't explain how Docker items go", () => {
  render(
    <ConfirmDialog
      items={[dockerCand({ id: "docker:build-cache" })]}
      dryRun
      onConfirm={() => {}}
      onCancel={() => {}}
    />,
  );
  expect(screen.getByRole("dialog").textContent).not.toContain("compacted");
});

test("Android items are listed and how they go is said", () => {
  render(
    <ConfirmDialog
      items={[
        androidCand({ id: "android:build-tools:35.0.0", size: 139_000_000 }),
        androidCand({ id: "android:avd:Pixel", folder: "Pixel", size: 2000 }),
      ]}
      dryRun={false}
      onConfirm={() => {}}
      onCancel={() => {}}
    />,
  );
  expect(screen.getByText(`Build-tools 35.0.0 · ${humanSize(139_000_000)}`)).toBeTruthy();
  expect(screen.getByText(`Pixel · ${humanSize(2000)}`)).toBeTruthy();
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toContain("Emulators are deleted with their settings");
  expect(dialog.getAttribute("aria-describedby")!.split(" ").length).toBe(2);
});

test("a dry run doesn't explain how Android items go", () => {
  render(
    <ConfirmDialog
      items={[androidCand({ id: "android:build-tools:35.0.0" })]}
      dryRun
      onConfirm={() => {}}
      onCancel={() => {}}
    />,
  );
  expect(screen.getByRole("dialog").textContent).not.toContain("Emulators are deleted");
});

test("Recycle Bin mode says the items can be restored and what can't go there", () => {
  render(
    <ConfirmDialog
      items={[cand({ id: "a", size: 1000 }), cacheCand({ id: "cache:npm", size: 2000 })]}
      dryRun={false}
      recycle
      onConfirm={() => {}}
      onCancel={() => {}}
    />,
  );
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toContain("will be moved to the Recycle Bin, where they can be restored.");
  expect(dialog.textContent).toContain("rename them back");
  expect(dialog.textContent).toContain("A tool's clean can't go to the Recycle Bin");
  expect(screen.getByRole("button", { name: "Move to Recycle Bin" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Delete permanently" })).toBeNull();
});

test.each([
  [{ dryRun: true, recycle: false }, [cand({ id: "a" })], /^Dry run: check /, "primary"],
  [{ dryRun: false, recycle: false }, [cand({ id: "a" })], /^Delete .* permanently\?/, "danger"],
  [{ dryRun: false, recycle: true }, [cand({ id: "a" })], /^Move .* to the Recycle Bin\?/, "primary"],
  [
    { dryRun: false, recycle: true },
    [cand({ id: "a" }), dockerCand({ id: "docker:build-cache" })],
    /^Clean .*\? Some items are deleted permanently/,
    "danger",
  ],
])("the heading says what will happen (%j)", (mode, items, heading, button) => {
  render(<ConfirmDialog items={items} {...mode} onConfirm={() => {}} onCancel={() => {}} />);
  expect(screen.getByRole("dialog", { name: heading })).toBeTruthy();
  const buttons = screen.getAllByRole("button");
  expect(buttons[buttons.length - 1].className).toBe(button);
});
