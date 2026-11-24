import type { Candidate } from "../api";

export function initialSelection(cands: Candidate[]): Set<string> {
  return new Set(cands.filter((c) => c.eligible && c.preTicked).map((c) => c.id));
}

export function toggle(sel: ReadonlySet<string>, c: Candidate): Set<string> {
  const next = new Set(sel);
  if (!c.eligible) return next;
  if (next.has(c.id)) next.delete(c.id);
  else next.add(c.id);
  return next;
}

export function setMany(sel: ReadonlySet<string>, cands: Candidate[], on: boolean): Set<string> {
  const next = new Set(sel);
  for (const c of cands) {
    if (!c.eligible) continue;
    if (on) next.add(c.id);
    else next.delete(c.id);
  }
  return next;
}

export function selectedBytes(sel: ReadonlySet<string>, cands: Candidate[]): number {
  return cands.reduce((s, c) => (c.eligible && sel.has(c.id) ? s + (c.size ?? 0) : s), 0);
}