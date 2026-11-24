import type { Candidate } from "../api";

export function cand(over: Partial<Candidate> & { id: string }): Candidate {
  return {
    kind: "projectFolder",
    path: over.id,
    folder: "node_modules",
    project: "C:\\p",
    size: 100,
    badge: "clean",
    lastTouched: 0,
    eligible: true,
    reason: null,
    note: null,
    preTicked: false,
    tickReason: null,
    canonical: over.id,
    ...over,
  };
}
export function cacheCand(over: Partial<Candidate> & { id: string }): Candidate {
  return cand({
    kind: "cache",
    folder: "npm cache",
    project: "Global caches",
    badge: "notApplicable",
    lastTouched: null,
    ...over,
  });
}
