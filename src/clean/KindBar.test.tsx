import { render, screen } from "@testing-library/react";
import { humanSize } from "../format";
import { KindBar, kindTotals } from "./KindBar";
import { cacheCand, cand, dockerCand } from "./testData";

test("sums eligible sizes per kind, in a fixed order, skipping empty kinds", () => {
  const list = [
    dockerCand({ id: "d", size: 3 }),
    cand({ id: "a", size: 10 }),
    cand({ id: "b", size: 5, eligible: false }),
    cacheCand({ id: "cache:npm", size: 0 }),
  ];
  expect(kindTotals(list)).toEqual([
    { kind: "projectFolder", bytes: 10 },
    { kind: "docker", bytes: 3 },
  ]);
});

test("names every kind and size for screen readers; nothing when nothing is reclaimable", () => {
  const { rerender } = render(
    <KindBar cands={[cand({ id: "a", size: 2048 }), cacheCand({ id: "cache:npm", size: 1024 })]} />,
  );
  expect(screen.getByRole("img").getAttribute("aria-label")).toBe(
    `Reclaimable by kind: Project folders ${humanSize(2048)}, Caches ${humanSize(1024)}`,
  );
  rerender(<KindBar cands={[cand({ id: "a", size: 0 })]} />);
  expect(screen.queryByRole("img")).toBeNull();
});
