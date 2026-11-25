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
export function dockerCand(over: Partial<Candidate> & { id: string }): Candidate {
  const folder = over.folder ?? "Build cache";
  return cand({
    kind: "docker",
    path: `Docker (desktop-linux): ${folder}`,
    folder,
    project: "Docker",
    badge: "notApplicable",
    lastTouched: null,
    canonical: "",
    docker: { context: "desktop-linux", endpoint: "npipe:////./pipe/x", items: [] },
    ...over,
  });
}
export function androidCand(over: Partial<Candidate> & { id: string }): Candidate {
  return cand({
    kind: "android",
    path: "C:\\Sdk\\build-tools\\35.0.0",
    folder: "Build-tools 35.0.0",
    project: "Android",
    badge: "notApplicable",
    lastTouched: null,
    ...over,
  });
}
