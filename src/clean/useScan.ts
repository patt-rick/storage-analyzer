import { useCallback, useEffect, useRef, useState } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { api, events, type Candidate, type CandidateFound, type CandidateSized, type ScanResult } from "../api";
import { applySized, createBatcher } from "./batch";
import { initialSelection, setMany, toggle } from "./selection";

const STALE_SECS = 24 * 3600;

export function useScan() {
  const [result, setResult] = useState<ScanResult | null>(null);
  const [selection, setSelection] = useState<Set<string>>(() => new Set());
  const [scanning, setScanning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const scanId = useRef<string | null>(null);
  // Ids already shown for the current scan: a repeated `candidate-found` is dropped.
  const seen = useRef<Set<string>>(new Set());
  // Ticks the user changed during the current scan (id -> ticked): scan-done
  // keeps them instead of re-applying the pre-ticks.
  const touched = useRef<Map<string, boolean>>(new Map());

  const show = useCallback((r: ScanResult | null) => {
    seen.current = new Set(r?.candidates.map((c) => c.id));
    setResult(r);
  }, []);

  const reload = useCallback(async () => {
    const r = await api.getResults();
    show(r);
    if (r) {
      // Keep the user's ticks, but drop items that vanished or became ineligible
      // (e.g. a git repository was found inside while sizing).
      const ok = new Set(r.candidates.filter((c) => c.eligible).map((c) => c.id));
      setSelection((prev) => new Set([...prev].filter((id) => ok.has(id))));
    }
    return r;
  }, [show]);

  // What is on screen, so a refused scan can put it back.
  const shown = useRef<{ result: ScanResult | null; selection: Set<string> }>({ result: null, selection: new Set() });
  useEffect(() => {
    shown.current = { result, selection };
  }, [result, selection]);

  const start = useCallback(async () => {
    const prev = { ...shown.current, scanId: scanId.current, touched: touched.current };
    const id = crypto.randomUUID();
    scanId.current = id;
    touched.current = new Map();
    setScanning(true);
    setError(null);
    setSelection(new Set());
    show({
      scanId: id,
      startedAt: Math.floor(Date.now() / 1000),
      finishedAt: null,
      candidates: [],
      skippedDirs: 0,
      cancelled: false,
    });
    try {
      await api.scanStart(id);
    } catch (e) {
      // Refused (busy, unreadable settings): the previous results stay.
      if (scanId.current === id) {
        scanId.current = prev.scanId;
        touched.current = prev.touched;
        show(prev.result);
        setSelection(prev.selection);
      }
      setScanning(false);
      throw e;
    }
  }, [show]);

  useEffect(() => {
    let disposed = false;
    const found = createBatcher<CandidateFound>((items) => {
      const cands: Candidate[] = [];
      for (const { candidate: c } of items) {
        if (seen.current.has(c.id)) continue;
        seen.current.add(c.id);
        cands.push(c);
      }
      if (!cands.length) return;
      setResult((r) => r && { ...r, candidates: [...r.candidates, ...cands] });
      // Provisional: the scan-done reload re-derives the ticks.
      setSelection((s) => {
        const next = new Set(s);
        for (const c of cands) if (c.eligible && c.preTicked) next.add(c.id);
        return next;
      });
    }, 100);
    const sized = createBatcher<CandidateSized>((items) => setResult((r) => r && applySized(r, items)), 100);
    const offs: Promise<UnlistenFn>[] = [
      events.onFound((e) => {
        if (e.scanId === scanId.current) found.push(e);
      }),
      events.onSized((e) => {
        if (e.scanId === scanId.current) sized.push(e);
      }),
      events.onDone((e) => finish(e.scanId)),
    ];
    // The scan `id` ended: show its stored results.
    function finish(id: string) {
      if (id !== scanId.current) return;
      found.flush();
      sized.flush();
      setScanning(false);
      // The stored result is the truth: rows refused while sizing lose
      // their streamed tick here.
      void api.getResults().then(
        (r) => {
          if (disposed || scanId.current !== id) return; // a newer scan started
          scanId.current = r?.scanId ?? null;
          show(r);
          const choice = touched.current;
          setSelection(
            new Set(
              (r?.candidates ?? []).filter((c) => c.eligible && (choice.get(c.id) ?? c.preTicked)).map((c) => c.id),
            ),
          );
        },
        (err) => {
          if (!disposed) setError(String(err));
        },
      );
    }
    void (async () => {
      // Listening first, so nothing the running scan sends from here is lost.
      await Promise.all(offs);
      const results = api.getResults();
      results.catch(() => {}); // reported below, if still wanted
      const status = await api.scanStatus().catch(() => null);
      // A scan started meanwhile (Rescan clicked): this load is stale.
      if (disposed || scanId.current !== null) return;
      // Reloaded mid-scan: follow that scan; starting another would be refused.
      if (status?.busy === "scanning" && status.scanId) {
        const id = status.scanId;
        scanId.current = id;
        touched.current = new Map();
        setScanning(true);
        setSelection(new Set());
        show({
          scanId: id,
          startedAt: Math.floor(Date.now() / 1000),
          finishedAt: null,
          candidates: [],
          skippedDirs: 0,
          cancelled: false,
        });
        // It may have ended before we listened: then its scan-done is gone.
        const again = await api.scanStatus().catch(() => null);
        if (!disposed && !(again?.busy === "scanning" && again.scanId === id)) finish(id);
        return;
      }
      let r: ScanResult | null;
      try {
        r = await results;
      } catch (err) {
        if (!disposed) setError(String(err));
        return;
      }
      // A scan started meanwhile (Rescan clicked): this load is stale.
      if (disposed || scanId.current !== null) return;
      if (r) {
        scanId.current = r.scanId;
        show(r);
        setSelection(initialSelection(r.candidates));
      }
      const stale = !r || !r.finishedAt || Date.now() / 1000 - r.finishedAt > STALE_SECS;
      // Mid-clean a scan would be refused; the clean's end reloads the results.
      if (stale && status?.busy !== "cleaning" && status?.busy !== "updating") await start().catch((err) => !disposed && setError(String(err)));
    })();
    return () => {
      disposed = true;
      found.dispose();
      sized.dispose();
      offs.forEach((p) => void p.then((off) => off()));
    };
  }, [show, start]);

  return {
    result,
    selection,
    scanning,
    error,
    start,
    reload,
    cancel: () => api.scanCancel(),
    toggle: (c: Candidate) =>
      setSelection((s) => {
        const next = toggle(s, c);
        if (c.eligible) touched.current.set(c.id, next.has(c.id));
        return next;
      }),
    setGroup: (cands: Candidate[], on: boolean) =>
      setSelection((s) => {
        for (const c of cands) if (c.eligible) touched.current.set(c.id, on);
        return setMany(s, cands, on);
      }),
    markExcluded: (id: string) => {
      setResult(
        (r) =>
          r && {
            ...r,
            candidates: r.candidates.map((c) =>
              c.id === id ? { ...c, eligible: false, preTicked: false, reason: "Excluded by you" } : c,
            ),
          },
      );
      touched.current.set(id, false);
      setSelection((s) => {
        const next = new Set(s);
        next.delete(id);
        return next;
      });
    },
  };
}
