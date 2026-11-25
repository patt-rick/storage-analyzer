import { useCallback, useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { open } from "@tauri-apps/plugin-dialog";
import { api, type Settings } from "../api";
import { useModal } from "./useModal";

/** The backend saved the settings but couldn't change the Run value. */
const SAVED_BUT = "Settings saved, but";
/** Highest reminder threshold accepted (GB); the backend holds a u32. */
const MAX_REMIND_GB = 100_000;

const lines = (t: string) =>
  t
    .split("\n")
    .map((x) => x.trim())
    .filter(Boolean);

export function SettingsPanel({
  onClose,
  busy = false,
}: {
  /** `warning`: saved, but something that goes with the save failed. */
  onClose: (saved: Settings | null, warning?: string) => void;
  /** A clean is running: saving now would change exclusions mid-clean. */
  busy?: boolean;
}) {
  const [s, setS] = useState<Settings | null>(null);
  const [names, setNames] = useState("");
  const [paths, setPaths] = useState("");
  const [remind, setRemind] = useState("");
  const [error, setError] = useState<string | null>(null);
  const modalRef = useModal();

  // The form only appears once the real settings loaded: editing defaults
  // instead could overwrite the user's exclusions on Save.
  const load = useCallback(() => {
    setError(null);
    void api.getSettings().then(
      (v) => {
        setS(v);
        setNames(v.nameExclusions.join("\n"));
        setPaths(v.pathExclusions.join("\n"));
        setRemind(String(v.reminderGb));
      },
      (e) => setError(String(e)),
    );
  }, []);
  useEffect(load, [load]);

  if (!s) {
    if (!error) return null;
    return createPortal(
      <div className="modal-backdrop" ref={modalRef}>
        <div className="modal" role="dialog" aria-modal="true" aria-label="Settings" tabIndex={-1}>
          <h2>Settings</h2>
          <div className="error">{error}</div>
          <div className="modal-actions">
            <button onClick={() => onClose(null)}>Close</button>
            <button className="primary" onClick={load}>
              Retry
            </button>
          </div>
        </div>
      </div>,
      document.body,
    );
  }

  async function addRoot() {
    const dir = await open({ directory: true, multiple: false });
    if (typeof dir === "string" && s) setS({ ...s, roots: [...s.roots, dir] });
  }

  async function save() {
    if (!s || busy) return;
    const next: Settings = {
      ...s,
      nameExclusions: lines(names),
      pathExclusions: lines(paths),
      reminderGb: Math.min(MAX_REMIND_GB, Math.max(1, Math.floor(Number(remind)) || 1)),
    };
    try {
      await api.setSettings(next);
    } catch (e) {
      const msg = String(e);
      // Saved: close as saved, so the page uses the new settings, and say
      // what failed. Staying open would offer a Save that fails the same way.
      if (msg.startsWith(SAVED_BUT)) {
        onClose(next, msg);
        return;
      }
      setError(msg);
      return;
    }
    onClose(next);
  }

  return createPortal(
    <div className="modal-backdrop" ref={modalRef}>
      <div className="modal" role="dialog" aria-modal="true" aria-label="Settings" tabIndex={-1}>
        <h2>Settings</h2>
        {error && <div className="error">{error}</div>}
        <label>Folders to scan</label>
        <ul className="roots">
          {s.roots.map((r) => (
            <li key={r}>
              <span>{r}</span>
              <button onClick={() => setS({ ...s, roots: s.roots.filter((x) => x !== r) })}>Remove</button>
            </li>
          ))}
        </ul>
        <button onClick={() => void addRoot().catch((e) => setError(String(e)))}>Add folder…</button>{" "}
        <button
          onClick={() =>
            void api.listDrives().then(
              (ds) => setS({ ...s, roots: [...new Set([...s.roots, ...ds.map((d) => d.name)])] }),
              (e) => setError(String(e)),
            )
          }
        >
          Add all drives
        </button>
        <label htmlFor="age">Pre-tick projects untouched for (days)</label>
        <input
          id="age"
          type="number"
          min={1}
          value={s.ageDays}
          onChange={(e) => setS({ ...s, ageDays: Math.max(1, Number(e.target.value) || 1) })}
        />
        <label htmlFor="names">Never sweep folders named (one per line, * and ? allowed)</label>
        <textarea id="names" value={names} onChange={(e) => setNames(e.target.value)} />
        <label htmlFor="paths">Never sweep anything under these paths (one per line)</label>
        <textarea id="paths" value={paths} onChange={(e) => setPaths(e.target.value)} />
        <label>
          <input type="checkbox" checked={s.dryRun} onChange={(e) => setS({ ...s, dryRun: e.target.checked })} /> Dry
          run: log what would be deleted, delete nothing
        </label>
        <label>
          <input type="checkbox" checked={s.recycle} onChange={(e) => setS({ ...s, recycle: e.target.checked })} />{" "}
          Move to the Recycle Bin instead of deleting permanently (tool-cleaned caches and Docker items can't go
          there; a full bin makes Windows drop its oldest items)
        </label>
        <label>
          <input
            type="checkbox"
            checked={s.autostart}
            onChange={(e) => setS({ ...s, autostart: e.target.checked })}
          />{" "}
          Start Sweep in the tray when I sign in to Windows
        </label>
        <label htmlFor="remind">Remind me when at least this much can be reclaimed (GB)</label>
        <input
          id="remind"
          type="number"
          min={1}
          step={1}
          value={remind}
          onChange={(e) => setRemind(e.target.value)}
        />
        <div className="modal-actions">
          <button onClick={() => onClose(null)}>Cancel</button>
          <button className="primary" disabled={busy} onClick={() => void save()}>
            Save
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
