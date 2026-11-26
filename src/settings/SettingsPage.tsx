import { useCallback, useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, type Settings } from "../api";
import { Icon } from "../components/icons";
import { Switch } from "../components/Switch";
import { UpdateCheck } from "../update/UpdateCheck";
import type { Updater } from "../update/useUpdater";

/** The backend saved the settings but couldn't change the Run value. */
const SAVED_BUT = "Settings saved, but";
/** Highest reminder threshold accepted (GB); the backend holds a u32. */
const MAX_REMIND_GB = 100_000;

const lines = (t: string) =>
  t
    .split("\n")
    .map((x) => x.trim())
    .filter(Boolean);

/** What the page edits: the settings, with the list fields as typed text. */
interface Form {
  s: Settings;
  names: string;
  paths: string;
  remind: string;
  /** Typed as text, like `remind`: clearing it to type a new number works. */
  age: string;
}

const formOf = (s: Settings): Form => ({
  s,
  names: s.nameExclusions.join("\n"),
  paths: s.pathExclusions.join("\n"),
  remind: String(s.reminderGb),
  age: String(s.ageDays),
});

/** The settings a form would save. */
function settingsOf(f: Form): Settings {
  return {
    ...f.s,
    nameExclusions: lines(f.names),
    pathExclusions: lines(f.paths),
    reminderGb: Math.min(MAX_REMIND_GB, Math.max(1, Math.floor(Number(f.remind)) || 1)),
    ageDays: Math.max(1, Math.floor(Number(f.age)) || 1),
  };
}

const same = (a: Settings, b: Settings) => JSON.stringify(a) === JSON.stringify(b);
const fold = (x: string) => x.toLowerCase();
/** `ours`, plus what `now` has that `before` hadn't (added elsewhere meanwhile). */
function keepAdded(ours: string[], before: string[], now: string[]): string[] {
  const had = new Set(before.map(fold));
  const have = new Set(ours.map(fold));
  return [...ours, ...now.filter((x) => !had.has(fold(x)) && !have.has(fold(x)))];
}

/**
 * Settings as a page. Edits stay while you visit other pages; a Save bar
 * shows while they differ from what's saved. `busy`: a scan or clean runs,
 * so saving (which reloads the Clean results) waits.
 */
export function SettingsPage({
  active,
  busy,
  onSaved,
  onDirty,
  updater,
}: {
  active: boolean;
  busy: boolean;
  /** `warning`: saved, but something that goes with the save failed. */
  onSaved: (s: Settings, warning?: string) => void;
  /** Unsaved edits exist (the rest of the app says so: they don't apply yet). */
  onDirty?: (dirty: boolean) => void;
  /** Version and "Check for updates" (App section). */
  updater?: Updater;
}) {
  const [form, setForm] = useState<Form | null>(null);
  const [saved, setSaved] = useState<Settings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const dirty = !!form && !!saved && !same(settingsOf(form), saved);

  // The form only appears once the real settings loaded: editing defaults
  // instead could overwrite the user's exclusions on Save.
  const dirtyRef = useRef(dirty);
  dirtyRef.current = dirty;
  const loadId = useRef(0);
  const load = useCallback(() => {
    const id = ++loadId.current;
    setError(null);
    void api.getSettings().then(
      (v) => {
        // A newer read won, or edits began while this one was on its way: keep them.
        if (id !== loadId.current || dirtyRef.current) return;
        setSaved(v);
        setForm(formOf(v));
      },
      (e) => id === loadId.current && setError(String(e)),
    );
  }, []);

  const dirtyCb = useRef(onDirty);
  dirtyCb.current = onDirty;
  useEffect(() => dirtyCb.current?.(dirty), [dirty]);

  // Read when shown, unless there are unsaved edits (they stay; Save merges
  // anything added elsewhere meanwhile, e.g. "Never sweep this").
  useEffect(() => {
    if (active && !dirtyRef.current) load();
  }, [active, load]);

  if (!form || !saved) {
    return (
      <div className="settings">
        <h1 className="page-title">Settings</h1>
        {error && (
          <div className="error" role="alert">
            {error}{" "}
            <button className="link" onClick={load}>
              Retry
            </button>
          </div>
        )}
      </div>
    );
  }

  const s = form.s;
  const setS = (next: Settings) => setForm({ ...form, s: next });

  async function addRoot() {
    const dir = await open({ directory: true, multiple: false });
    if (typeof dir === "string") setForm((f) => f && { ...f, s: { ...f.s, roots: [...new Set([...f.s.roots, dir])] } });
  }

  async function save() {
    if (!form || !saved || busy || saving) return;
    setSaving(true);
    setError(null);
    setNotice(null);
    const settle = (next: Settings) => {
      setSaved(next);
      setForm(formOf(next));
      setSaving(false);
    };
    let next = settingsOf(form);
    try {
      // Exclusions added elsewhere since this page read them are kept.
      const now = await api.getSettings();
      next = {
        ...next,
        pathExclusions: keepAdded(next.pathExclusions, saved.pathExclusions, now.pathExclusions),
        nameExclusions: keepAdded(next.nameExclusions, saved.nameExclusions, now.nameExclusions),
      };
      await api.setSettings(next);
    } catch (e) {
      const msg = String(e);
      if (!msg.startsWith(SAVED_BUT)) {
        setError(msg);
        setSaving(false);
        return;
      }
      // Saved: what failed goes with it is said, the page uses the new settings.
      setNotice(msg);
      settle(next);
      onSaved(next, msg);
      return;
    }
    settle(next);
    onSaved(next);
  }

  return (
    <div className="settings-wrap">
      {/* Nothing is editable while a save runs: what it saved is what the form shows after. */}
      <fieldset className="settings" disabled={saving}>
        <h1 className="page-title">Settings</h1>
        {error && (
          <div className="error" role="alert">
            {error}
          </div>
        )}
        {notice && (
          <div className="notice" role="status">
            {notice}
          </div>
        )}

        <h2 className="sec">Folders to scan</h2>
        <ul className="roots">
          {s.roots.length === 0 && <li className="muted">No folders yet: add the ones that hold your projects.</li>}
          {s.roots.map((r) => (
            <li key={r}>
              <Icon name="folder" />
              <span className="root-path">{r}</span>
              <button className="ghost" onClick={() => setS({ ...s, roots: s.roots.filter((x) => x !== r) })}>
                Remove
              </button>
            </li>
          ))}
        </ul>
        <div className="row-actions">
          <button onClick={() => void addRoot().catch((e) => setError(String(e)))}>Add folder…</button>
          <button
            onClick={() =>
              void api.listDrives().then(
                (ds) =>
                  setForm(
                    (f) => f && { ...f, s: { ...f.s, roots: [...new Set([...f.s.roots, ...ds.map((d) => d.name)])] } },
                  ),
                (e) => setError(String(e)),
              )
            }
          >
            Add all drives
          </button>
        </div>

        <h2 className="sec">Rules</h2>
        <div className="set-row">
          <div className="set-text">
            <label htmlFor="age">Pre-tick projects untouched for (days)</label>
            <div id="age-hint" className="muted small">
              Older project folders start ticked
            </div>
          </div>
          <input
            id="age"
            aria-describedby="age-hint"
            className="num"
            type="number"
            min={1}
            value={form.age}
            onChange={(e) => setForm({ ...form, age: e.target.value })}
          />
        </div>
        <div className="set-row top">
          <div className="set-text">
            <label htmlFor="names">Never sweep folders named</label>
            <div id="names-hint" className="muted small">
              One per line, * and ? allowed
            </div>
          </div>
          <textarea
            id="names"
            aria-describedby="names-hint"
            value={form.names}
            onChange={(e) => setForm({ ...form, names: e.target.value })}
          />
        </div>
        <div className="set-row top">
          <div className="set-text">
            <label htmlFor="paths">Never sweep anything under these paths</label>
            <div id="paths-hint" className="muted small">
              One per line
            </div>
          </div>
          <textarea
            id="paths"
            aria-describedby="paths-hint"
            value={form.paths}
            onChange={(e) => setForm({ ...form, paths: e.target.value })}
          />
        </div>

        <h2 className="sec">Cleaning</h2>
        <Switch
          checked={s.recycle}
          onChange={(on) => setS({ ...s, recycle: on })}
          label="Move to the Recycle Bin instead of deleting permanently"
          hint="Restorable. Tool-cleaned caches and Docker items can't go there; a full bin makes Windows drop its oldest items."
        />
        <Switch
          checked={s.dryRun}
          onChange={(on) => setS({ ...s, dryRun: on })}
          label="Dry run"
          hint="Log what would be deleted; delete nothing."
        />

        <h2 className="sec">App</h2>
        {updater && <UpdateCheck updater={updater} />}
        <Switch
          checked={s.autoUpdate}
          onChange={(on) => setS({ ...s, autoUpdate: on })}
          label="Check for updates automatically"
          hint="Once a day. Nothing installs until you press Install."
        />
        <Switch
          checked={s.autostart}
          onChange={(on) => setS({ ...s, autostart: on })}
          label="Start Sweep in the tray when I sign in to Windows"
        />
        <div className="set-row">
          <label className="set-text" htmlFor="remind">
            Remind me when at least this much can be reclaimed (GB)
          </label>
          <input
            id="remind"
            className="num"
            type="number"
            min={1}
            step={1}
            value={form.remind}
            onChange={(e) => setForm({ ...form, remind: e.target.value })}
          />
        </div>
      </fieldset>

      {dirty && (
        <div className="save-bar" role="region" aria-label="Unsaved changes">
          <span className="save-bar-text">
            {busy
              ? "You have unsaved changes. Saving waits until the scan or clean finishes."
              : "You have unsaved changes"}
          </span>
          <button disabled={saving} onClick={() => setForm(formOf(saved))}>
            Discard
          </button>
          <button className="primary" disabled={busy || saving} onClick={() => void save()}>
            Save
          </button>
        </div>
      )}
    </div>
  );
}
