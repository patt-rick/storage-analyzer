import type { CandidateSized, ScanResult } from "../api";

export interface Batcher<T> {
  push(item: T): void;
  flush(): void;
  dispose(): void;
}

/** Collects items and applies them at most once per `ms`. */
export function createBatcher<T>(apply: (items: T[]) => void, ms: number): Batcher<T> {
  let buf: T[] = [];
  let timer: ReturnType<typeof setTimeout> | null = null;
  const flush = () => {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    if (!buf.length) return;
    const items = buf;
    buf = [];
    apply(items);
  };
  return {
    push(item) {
      buf.push(item);
      if (!timer) timer = setTimeout(flush, ms);
    },
    flush,
    dispose() {
      if (timer) clearTimeout(timer);
      timer = null;
      buf = [];
    },
  };
}

// Drops updates for ids not yet seen: relies on found-before-sized, and the scan-done reload fixes any gap.
export function applySized(r: ScanResult, updates: CandidateSized[]): ScanResult {
  const byId = new Map(updates.map((u) => [u.id, u]));
  return {
    ...r,
    candidates: r.candidates.map((c) => {
      const u = byId.get(c.id);
      return u ? { ...c, size: u.size, note: u.note ?? c.note } : c;
    }),
  };
}