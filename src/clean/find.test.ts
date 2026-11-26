import { filterCandidates, hiddenTicked, isFiltering, kindsPresent, matches, NO_FILTER } from "./find";
import { androidCand, cacheCand, cand, dockerCand } from "./testData";

const web = cand({
  id: "1",
  project: "C:\\code\\web-app",
  folder: "node_modules",
  path: "C:\\code\\web-app\\node_modules",
});
const api = cand({
  id: "2",
  project: "C:\\code\\api",
  folder: "target",
  path: "C:\\code\\api\\target",
  note: "Rust build",
});
const npm = cacheCand({ id: "cache:npm", folder: "npm cache" });
const img = dockerCand({
  id: "docker:images",
  folder: "Unused images",
  docker: { context: "x", endpoint: "y", items: [{ id: "sha", labels: ["postgres:16"] }] },
});
const tools = androidCand({ id: "android:bt", folder: "Build-tools 34.0.0" });
const all = [web, api, npm, img, tools];

test("search is case-insensitive, every term must match", () => {
  expect(matches(web, "WEB node")).toBe(true);
  expect(matches(web, "web target")).toBe(false);
  expect(matches(web, "   ")).toBe(true);
});

test("search treats / and \\ alike", () => {
  expect(matches(web, "code/web-app")).toBe(true);
});

test("search finds Docker tags, not reasons or notes", () => {
  expect(matches(img, "postgres")).toBe(true);
  expect(matches(api, "rust")).toBe(false);
  expect(matches(cand({ id: "r", tickReason: "Not touched in 90 days" }), "days")).toBe(false);
});

test("kind filter and ticked-only snapshot", () => {
  expect(filterCandidates(all, { ...NO_FILTER, kind: "cache" })).toEqual([npm]);
  expect(filterCandidates(all, { ...NO_FILTER, only: new Set(["2", "gone"]) })).toEqual([api]);
  expect(filterCandidates(all, NO_FILTER)).toBe(all);
  expect(isFiltering(NO_FILTER)).toBe(false);
  expect(isFiltering({ ...NO_FILTER, query: " " })).toBe(false);
});

test("kinds present come in a fixed order", () => {
  expect(kindsPresent([tools, web, img])).toEqual(["projectFolder", "docker", "android"]);
});

test("hidden ticked items are the eligible ticked ones not shown", () => {
  const off = cand({ id: "3", eligible: false });
  const h = hiddenTicked([...all, off], [web], new Set(["1", "2", "3"]));
  expect(h).toEqual([api]);
});
