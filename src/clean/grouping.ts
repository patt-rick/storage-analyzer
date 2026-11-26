import type { Candidate } from "../api";
import type { SortBy } from "./find";
import { selectedBytes } from "./selection";

export type GroupBy = "project" | "kind";

export interface Group {
  key: string;
  label: string;
  candidates: Candidate[];
  total: number;
}

export type Row = { type: "group"; group: Group } | { type: "item"; candidate: Candidate };

const bySizeDesc = (a: Candidate, b: Candidate) => (b.size ?? 0) - (a.size ?? 0);
const byId = (a: Candidate, b: Candidate) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
const collator = new Intl.Collator(undefined, { sensitivity: "base", numeric: true });

/**
 * A row's name: a cache, Docker or Android row by its label; a project folder
 * by whichever of folder and project the grouping doesn't already show.
 */
export function rowTitle(c: Candidate, by: GroupBy): string {
  return c.kind !== "projectFolder" || by === "project" ? c.folder : c.project;
}

/** Oldest first; no date last. */
function byAge(a: number | null, b: number | null): number {
  if (a == null || b == null) return a == null ? (b == null ? 0 : 1) : -1;
  return a - b;
}

function itemOrder(sort: SortBy, by: GroupBy) {
  return (a: Candidate, b: Candidate) =>
    (sort === "oldest"
      ? byAge(a.lastTouched, b.lastTouched)
      : sort === "name"
        ? collator.compare(rowTitle(a, by), rowTitle(b, by))
        : 0) ||
    bySizeDesc(a, b) ||
    byId(a, b);
}

function oldest(g: Group): number | null {
  let o: number | null = null;
  for (const c of g.candidates) if (c.lastTouched != null && (o == null || c.lastTouched < o)) o = c.lastTouched;
  return o;
}

export const CACHE_GROUP = "Global caches";
/** The caches group's key in the kind view (":" can't occur in a folder name). */
export const CACHE_KEY = ":caches";

export const DOCKER_GROUP = "Docker";
/** The Docker group's key in the kind view. */
export const DOCKER_KEY = ":docker";
export const ANDROID_GROUP = "Android";
/** The Android group's key in the kind view. */
export const ANDROID_KEY = ":android";

/** Group key and label. Caches, and Docker, each form one group in both views (":" can't occur in a folder name). */
function groupOf(c: Candidate, by: GroupBy): { key: string; label: string } {
  if (by === "project") return { key: c.project, label: c.project };
  if (c.kind === "cache") return { key: CACHE_KEY, label: CACHE_GROUP };
  if (c.kind === "docker") return { key: DOCKER_KEY, label: DOCKER_GROUP };
  if (c.kind === "android") return { key: ANDROID_KEY, label: ANDROID_GROUP };
  const k = c.folder.toLowerCase();
  return { key: k, label: k };
}

export function groupCandidates(cands: Candidate[], by: GroupBy, sort: SortBy = "size"): Group[] {
  const map = new Map<string, Group>();
  for (const c of cands) {
    const { key, label } = groupOf(c, by);
    let g = map.get(key);
    if (!g) {
      g = { key, label, candidates: [], total: 0 };
      map.set(key, g);
    }
    g.candidates.push(c);
    g.total += c.size ?? 0;
  }
  const groups = [...map.values()];
  const items = itemOrder(sort, by);
  for (const g of groups) g.candidates.sort(items);
  const bySize = (a: Group, b: Group) => b.total - a.total || (a.key < b.key ? -1 : a.key > b.key ? 1 : 0);
  if (sort === "size") return groups.sort(bySize);
  if (sort === "name") return groups.sort((a, b) => collator.compare(a.label, b.label) || bySize(a, b));
  const age = new Map(groups.map((g) => [g.key, oldest(g)]));
  return groups.sort((a, b) => byAge(age.get(a.key)!, age.get(b.key)!) || bySize(a, b));
}

/** "folder(s)" while every item is a project folder; "item(s)" once caches are in. */
export function noun(items: Candidate[], n: number = items.length): string {
  const word = items.some((c) => c.kind !== "projectFolder") ? "item" : "folder";
  return n === 1 ? word : `${word}s`;
}

/** Header rows, and the items of the groups `isOpen` says are open (all, by default). */
export function flatten(groups: Group[], isOpen: (key: string) => boolean = () => true): Row[] {
  const rows: Row[] = [];
  for (const group of groups) {
    rows.push({ type: "group", group });
    if (!isOpen(group.key)) continue;
    for (const candidate of group.candidates) rows.push({ type: "item", candidate });
  }
  return rows;
}

export function totals(cands: Candidate[], sel: ReadonlySet<string>) {
  return {
    reclaimable: cands.reduce((s, c) => (c.eligible ? s + (c.size ?? 0) : s), 0),
    selected: selectedBytes(sel, cands),
    count: cands.length,
  };
}
