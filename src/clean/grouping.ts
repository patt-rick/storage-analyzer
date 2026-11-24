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

export function groupCandidates(cands: Candidate[], by: GroupBy): Group[] {
  const map = new Map<string, Group>();
  for (const c of cands) {
    const key = by === "project" ? c.project : c.folder.toLowerCase();
    let g = map.get(key);
    if (!g) {
      g = { key, label: by === "project" ? c.project : key, candidates: [], total: 0 };
      map.set(key, g);
    }
    g.candidates.push(c);
    g.total += c.size ?? 0;
  }
  const groups = [...map.values()];
  for (const g of groups) g.candidates.sort(bySizeDesc);
  return groups.sort((a, b) => b.total - a.total);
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