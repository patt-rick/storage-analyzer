import { useCallback, useEffect, useRef, useState } from "react";
import { api, events, type UpdateInfo } from "../api";

export type UpdatePhase =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "upToDate" }
  | { kind: "downloading"; pct: number | null }
  | { kind: "error"; message: string; during: "check" | "install" };

export interface Updater {
  /** This Sweep's version ("" until known). */
  current: string;
  /** A newer version, found by the daily look or a check. */
  available: UpdateInfo | null;
  phase: UpdatePhase;
  check: () => void;
  install: () => void;
}

/**
 * The window's view of updates. The daily look runs in the backend (the
 * window may be closed); this reads what it found, listens for news, and
 * runs a manual check or the install. Installing ends Sweep (the installer
 * starts the new version), so success is never seen here.
 */
export function useUpdater(): Updater {
  const [current, setCurrent] = useState("");
  const [available, setAvailable] = useState<UpdateInfo | null>(null);
  const [phase, setPhase] = useState<UpdatePhase>({ kind: "idle" });
  const checking = useRef(false);
  const installing = useRef(false);

  useEffect(() => {
    void api.updateStatus().then(
      (s) => {
        setCurrent(s.current);
        setAvailable((a) => a ?? s.available);
      },
      () => {},
    );
    const offs = [
      events.onUpdateAvailable((u) => setAvailable(u)),
      events.onUpdateProgress((p) =>
        setPhase({
          kind: "downloading",
          pct: p.total ? Math.min(100, Math.round((p.downloaded / p.total) * 100)) : null,
        }),
      ),
    ];
    return () => offs.forEach((p) => void p.then((off) => off()));
  }, []);

  const check = useCallback(() => {
    if (checking.current || installing.current) return;
    checking.current = true;
    setPhase({ kind: "checking" });
    void api.updateCheck().then(
      (u) => {
        checking.current = false;
        setAvailable(u);
        setPhase(u ? { kind: "idle" } : { kind: "upToDate" });
      },
      (e) => {
        checking.current = false;
        setPhase({ kind: "error", message: String(e), during: "check" });
      },
    );
  }, []);

  // A check still running doesn't swallow the click: the backend checks again anyway.
  const install = useCallback(() => {
    if (installing.current) return;
    installing.current = true;
    setPhase({ kind: "downloading", pct: null });
    void api.updateInstall().then(
      // Only reached where the installer doesn't end Sweep.
      () => {
        installing.current = false;
        setPhase({ kind: "idle" });
      },
      (e) => {
        installing.current = false;
        setPhase({ kind: "error", message: String(e), during: "install" });
        // A pulled release: the backend found nothing, so the banner goes.
        if (String(e).includes("already up to date")) setAvailable(null);
      },
    );
  }, []);

  return { current, available, phase, check, install };
}
