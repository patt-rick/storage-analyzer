import type { Candidate } from "../api";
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

export function groupCandidates(cands: Candidate[], by: GroupBy): Group[] {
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
  for (const g of groups) g.candidates.sort(bySizeDesc);
  return groups.sort((a, b) => b.total - a.total);
}

/** "folder(s)" while every item is a project folder; "item(s)" once caches are in. */
export function noun(items: Candidate[], n: number = items.length): string {
  const word = items.some((c) => c.kind !== "projectFolder") ? "item" : "folder";
  return n === 1 ? word : `${word}s`;
}

export function flatten(groups: Group[]): Row[] {
  const rows: Row[] = [];
  for (const group of groups) {
    rows.push({ type: "group", group });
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