import type { Candidate, CandidateKind } from "../api";

export type SortBy = "size" | "oldest" | "name";
export type KindFilter = "all" | CandidateKind;

export const KIND_LABEL: Record<CandidateKind, string> = {
  projectFolder: "Project folders",
  cache: "Caches",
  docker: "Docker",
  android: "Android",
};
const KIND_ORDER: CandidateKind[] = ["projectFolder", "cache", "docker", "android"];

const norm = (s: string) => s.replace(/\//g, "\\").toLowerCase();

// A candidate's search text, built once (a sized row is a new object, so it never goes stale).
const texts = new WeakMap<Candidate, string>();
function textOf(c: Candidate): string {
  let t = texts.get(c);
  if (t === undefined) {
    t = norm([c.project, c.folder, c.path, ...(c.docker?.items.flatMap((i) => i.labels) ?? [])].join("\n"));
    texts.set(c, t);
  }
  return t;
}

/**
 * Every whitespace-separated term of `query` occurs in the candidate's project,
 * folder, path or Docker tags (not its reasons: "days" would match nearly every row).
 */
export function matches(c: Candidate, query: string): boolean {
  const terms = norm(query).split(/\s+/).filter(Boolean);
  if (!terms.length) return true;
  const text = textOf(c);
  return terms.every((t) => text.includes(t));
}

export interface Filter {
  query: string;
  kind: KindFilter;
  /** Ticked-only: the ids ticked when it was switched on. */
  only: ReadonlySet<string> | null;
}

export const NO_FILTER: Filter = { query: "", kind: "all", only: null };

export function isFiltering(f: Filter): boolean {
  return f.query.trim() !== "" || f.kind !== "all" || f.only !== null;
}

export function filterCandidates(cands: Candidate[], f: Filter): Candidate[] {
  if (!isFiltering(f)) return cands;
  return cands.filter(
    (c) => (f.kind === "all" || c.kind === f.kind) && (f.only === null || f.only.has(c.id)) && matches(c, f.query),
  );
}

/** The kinds in the scan, in a fixed order. */
export function kindsPresent(cands: Candidate[]): CandidateKind[] {
  const has = new Set(cands.map((c) => c.kind));
  return KIND_ORDER.filter((k) => has.has(k));
}

/** Ticked items a filter hides: they are still cleaned by Reclaim. */
export function hiddenTicked(all: Candidate[], shown: Candidate[], sel: ReadonlySet<string>): Candidate[] {
  const visible = new Set(shown.map((c) => c.id));
  return all.filter((c) => c.eligible && sel.has(c.id) && !visible.has(c.id));
}
