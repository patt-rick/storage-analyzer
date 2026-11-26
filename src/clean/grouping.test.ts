import { ANDROID_GROUP, ANDROID_KEY, DOCKER_GROUP, DOCKER_KEY, groupCandidates, flatten, noun, totals } from "./grouping";
import { androidCand, cacheCand, cand, dockerCand } from "./testData";

const items = [
  cand({ id: "1", project: "C:\\a", folder: "node_modules", size: 5 }),
  cand({ id: "2", project: "C:\\a", folder: "dist", size: 1 }),
  cand({ id: "3", project: "C:\\b", folder: "node_modules", size: 50 }),
  cand({ id: "4", project: "C:\\b", folder: "target", size: null }),
  cand({ id: "5", project: "C:\\c", folder: "target", size: 7, eligible: false }),
];

test("groups by project, largest group first, items by size", () => {
  const g = groupCandidates(items, "project");
  expect(g.map((x) => x.key)).toEqual(["C:\\b", "C:\\c", "C:\\a"]);
  expect(g[0].total).toBe(50);
  expect(g[2].candidates.map((c) => c.id)).toEqual(["1", "2"]);
});

test("groups by kind case-insensitively", () => {
  const g = groupCandidates(
    [...items, cand({ id: "6", folder: "Node_Modules", size: 1 })],
    "kind",
  );
  const nm = g.find((x) => x.key === "node_modules")!;
  expect(nm.candidates).toHaveLength(3);
  expect(nm.total).toBe(56);
});

test("flatten puts each group header before its items", () => {
  const rows = flatten(groupCandidates(items, "project"));
  expect(rows[0]).toMatchObject({ type: "group" });
  expect(rows).toHaveLength(3 + items.length);
});

test("reclaimable counts eligible sized items only", () => {
  const t = totals(items, new Set(["1", "5"]));
  expect(t.reclaimable).toBe(56);
  expect(t.selected).toBe(5);
  expect(t.count).toBe(5);
});
test("caches group together under Global caches in both views", () => {
  const list = [
    cacheCand({ id: "cache:npm", folder: "npm cache", size: 3 }),
    cacheCand({ id: "cache:pip", folder: "pip cache", size: 4 }),
    cand({ id: "x", folder: "node_modules", size: 1 }),
  ];
  for (const by of ["project", "kind"] as const) {
    const g = groupCandidates(list, by).find((x) => x.label === "Global caches")!;
    expect(g.candidates.map((c) => c.id)).toEqual(["cache:pip", "cache:npm"]);
    expect(g.total).toBe(7);
  }
});

test("noun says folders until caches are in", () => {
  expect(noun([cand({ id: "a" })])).toBe("folder");
  expect(noun([cand({ id: "a" }), cand({ id: "b" })])).toBe("folders");
  expect(noun([cand({ id: "a" }), cacheCand({ id: "cache:npm" })])).toBe("items");
  expect(noun([cacheCand({ id: "cache:npm" })], 1)).toBe("item");
});

test("Docker rows form one group in both views", () => {
  const rows = [
    dockerCand({ id: "docker:build-cache", size: 5 }),
    dockerCand({ id: "docker:unused-images", folder: "Unused tagged images", size: 7 }),
  ];
  expect(groupCandidates(rows, "kind").map((x) => [x.key, x.label, x.total])).toEqual([[DOCKER_KEY, DOCKER_GROUP, 12]]);
  expect(groupCandidates(rows, "project").map((x) => [x.key, x.total])).toEqual([["Docker", 12]]);
  expect(noun(rows)).toBe("items");
});

test("Android rows form one group in both views", () => {
  const rows = [
    androidCand({ id: "android:build-tools:35.0.0", size: 5 }),
    androidCand({ id: "android:avd:Pixel", folder: "Pixel", size: 9 }),
  ];
  expect(groupCandidates(rows, "kind").map((x) => [x.key, x.label, x.total])).toEqual([[ANDROID_KEY, ANDROID_GROUP, 14]]);
  expect(groupCandidates(rows, "project").map((x) => [x.key, x.total])).toEqual([["Android", 14]]);
});

test("oldest sort: oldest item and group first, undated last", () => {
  const list = [
    cand({ id: "n1", project: "C:\\new", lastTouched: 900, size: 1 }),
    cand({ id: "o1", project: "C:\\old", lastTouched: 100, size: 1 }),
    cand({ id: "o2", project: "C:\\old", lastTouched: 50, size: 1 }),
    cacheCand({ id: "cache:npm", size: 99 }),
  ];
  const g = groupCandidates(list, "project", "oldest");
  expect(g.map((x) => x.key)).toEqual(["C:\\old", "C:\\new", "Global caches"]);
  expect(g[0].candidates.map((c) => c.id)).toEqual(["o2", "o1"]);
});

test("name sort uses the name each row shows, numbers in order", () => {
  const list = [
    cand({ id: "a", project: "C:\\p10", folder: "dist" }),
    cand({ id: "b", project: "C:\\p9", folder: "dist" }),
    cand({ id: "c", project: "C:\\P1", folder: "Build" }),
  ];
  expect(groupCandidates(list, "project", "name").map((x) => x.key)).toEqual(["C:\\P1", "C:\\p9", "C:\\p10"]);
  const byKind = groupCandidates(list, "kind", "name");
  expect(byKind.map((x) => x.key)).toEqual(["build", "dist"]);
  expect(byKind[1].candidates.map((c) => c.id)).toEqual(["b", "a"]);
});

test("ties fall back to size, then id", () => {
  const list = [
    cand({ id: "z", lastTouched: 5, size: 1 }),
    cand({ id: "y", lastTouched: 5, size: 1 }),
    cand({ id: "x", lastTouched: 5, size: 2 }),
  ];
  expect(groupCandidates(list, "project", "oldest")[0].candidates.map((c) => c.id)).toEqual(["x", "y", "z"]);
});

test("flatten leaves out the items of closed groups", () => {
  const rows = flatten(groupCandidates(items, "project"), (k) => k !== "C:\\b");
  expect(rows.filter((r) => r.type === "item")).toHaveLength(3);
  expect(rows.filter((r) => r.type === "group")).toHaveLength(3);
});
