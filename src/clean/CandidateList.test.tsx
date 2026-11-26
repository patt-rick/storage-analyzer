import { render, screen } from "@testing-library/react";
import { CandidateList } from "./CandidateList";
import { Hero } from "./Hero";
import { flatten, groupCandidates, totals } from "./grouping";
import { cacheCand, cand, dockerCand } from "./testData";
import { humanSize } from "../format";

beforeAll(() => {
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, get: () => 600 });
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, get: () => 800 });
  // This version of the virtualizer reads the scroll element's client size.
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get: () => 600 });
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => 800 });
});

test("5,000 candidates: totals are exact and only visible rows render", () => {
  const items = Array.from({ length: 5000 }, (_, i) =>
    cand({ id: `c${i}`, project: `C:\\p${i % 50}`, size: 1_000_000, preTicked: i % 2 === 0 }),
  );
  const sel = new Set(items.filter((c) => c.preTicked).map((c) => c.id));
  const t = totals(items, sel);
  render(
    <>
      <Hero reclaimable={t.reclaimable} selected={t.selected} ticked={sel.size} count={t.count} noun="folders" mode={null} />
      <CandidateList
        rows={flatten(groupCandidates(items, "project"))}
        groupBy="project"
        selection={sel}
        now={0}
        onToggle={() => {}}
        onToggleGroup={() => {}}
        onContextMenu={() => {}}
      />
    </>,
  );
  expect(screen.getByTestId("reclaimable").textContent).toBe(humanSize(5000 * 1_000_000));
  expect(screen.getByTestId("selected").textContent).toBe(humanSize(2500 * 1_000_000));
  const rendered = document.querySelectorAll("[data-row]").length;
  expect(rendered).toBeGreaterThan(0);
  expect(rendered).toBeLessThan(100);
});

test("ineligible rows have a disabled checkbox and show the reason", () => {
  const items = [cand({ id: "x", eligible: false, reason: "Git tracks files in this folder" })];
  render(
    <CandidateList
      rows={flatten(groupCandidates(items, "project"))}
      groupBy="project"
      selection={new Set()}
      now={0}
      onToggle={() => {}}
      onToggleGroup={() => {}}
      onContextMenu={() => {}}
    />,
  );
  const box = screen.getByRole("checkbox", { name: "node_modules" }) as HTMLInputElement;
  expect(box.disabled).toBe(true);
  expect(screen.getByText("Git tracks files in this folder")).toBeTruthy();
});

test("an eligible row shows both its tick reason and its note", () => {
  const items = [
    cand({
      id: "C:\\p\\node_modules",
      tickReason: "Touched 3 days ago",
      note: "pnpm: deleting this may free little while the pnpm store remains",
    }),
  ];
  render(
    <CandidateList
      rows={flatten(groupCandidates(items, "project"))}
      groupBy="project"
      selection={new Set()}
      now={0}
      onToggle={() => {}}
      onToggleGroup={() => {}}
      onContextMenu={() => {}}
    />,
  );
  const box = screen.getByRole("checkbox", { name: "node_modules" });
  const sub = document.getElementById(box.getAttribute("aria-describedby")!)!;
  expect(sub.textContent).toBe(
    "Touched 3 days ago · pnpm: deleting this may free little while the pnpm store remains",
  );
  expect(box.getAttribute("title")).toBe("C:\\p\\node_modules");
});

test("a cache row is named by its label in both groupings and shows no git badge", () => {
  const c = cacheCand({ id: "cache:npm", folder: "npm cache", path: "C:\\L\\npm-cache" });
  for (const by of ["project", "kind"] as const) {
    const { unmount } = render(
      <CandidateList
        rows={flatten(groupCandidates([c], by))}
        groupBy={by}
        selection={new Set()}
        now={0}
        onToggle={() => {}}
        onToggleGroup={() => {}}
        onContextMenu={() => {}}
      />,
    );
    expect(screen.getByRole("checkbox", { name: "npm cache" })).toBeTruthy();
    expect(screen.getByText("Global caches")).toBeTruthy();
    expect(screen.queryByText(/git/)).toBeNull();
    unmount();
  }
});

test("a Docker row is named by its label in the kind view", () => {
  const c = dockerCand({ id: "docker:container:abc", folder: "demo-mysql", note: "Stopped container · image mysql:8.0" });
  render(
    <CandidateList
      rows={flatten(groupCandidates([c], "kind"))}
      groupBy="kind"
      selection={new Set()}
      now={0}
      onToggle={() => {}}
      onToggleGroup={() => {}}
      onContextMenu={() => {}}
    />,
  );
  expect(screen.getByRole("checkbox", { name: "demo-mysql" })).toBeTruthy();
  expect(screen.getByText("Stopped container · image mysql:8.0")).toBeTruthy();
});
