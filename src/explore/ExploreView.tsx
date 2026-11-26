import { useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { humanSize, percent } from "../format";
import {
  exploreApi,
  type CategoryUsage,
  type DriveInfo,
  type FileView,
  type NodeView,
  type ScanSummary,
  type TreemapItem,
} from "./exploreApi";
import { effectiveExcludes, loadExcludePrefs, saveExcludePrefs, type ExcludePrefs } from "./exclusions";
import { Treemap } from "./Treemap";
import { Icon } from "../components/icons";

/** Children arrive largest first; more rows than this hurt and add nothing. */
export const MAX_ROWS = 500;

interface Target {
  /** What is scanned: a drive's mount point ("C:\") or a picked folder. */
  path: string;
  title: string;
  sub: string;
  /** The drive's size, for the progress bar; `null` for a picked folder. */
  driveTotal: number | null;
}

/** "C:\" -> "C:". */
function driveLabel(name: string): string {
  const m = name.match(/^([A-Za-z]:)/);
  return m ? m[1] : name.replace(/[\\/]+$/, "").slice(0, 2) || name;
}

/** `base` + `\` + `seg`, without doubling the separator after a drive root. */
export function joinPath(base: string, seg: string): string {
  return /[\\/]$/.test(base) ? base + seg : `${base}\\${seg}`;
}

/** Breadcrumb segments from the scan root down to `current`. */
export function crumbs(root: string, current: string): { label: string; path: string }[] {
  if (!current) return [];
  const out = [{ label: root, path: root }];
  let acc = root;
  for (const seg of current.slice(root.length).split(/[\\/]/).filter(Boolean)) {
    acc = joinPath(acc, seg);
    out.push({ label: seg, path: acc });
  }
  return out;
}

const driveSub = (d: DriveInfo) => `${humanSize(d.free)} free / ${humanSize(d.total)}`;

/** The storage analyzer: scan a drive or folder, browse it as a tree and a treemap. */
export function ExploreView({ onScanning }: { onScanning?: (busy: boolean) => void } = {}) {
  const [drives, setDrives] = useState<DriveInfo[]>([]);
  const [target, setTarget] = useState<Target | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [prefs, setPrefs] = useState<ExcludePrefs>(loadExcludePrefs);
  const [scanning, setScanning] = useState(false);
  const [progress, setProgress] = useState<{ text: string; pct: number } | null>(null);
  const [summary, setSummary] = useState<ScanSummary | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [current, setCurrent] = useState("");
  const [children, setChildren] = useState<NodeView[] | null>(null);
  const [tiles, setTiles] = useState<TreemapItem[]>([]);
  const [largest, setLargest] = useState<FileView[] | null>(null);
  const [byType, setByType] = useState<CategoryUsage[] | null>(null);
  const [tab, setTab] = useState<"largest" | "bytype">("largest");
  // Only the newest navigation's answers are shown (fast clicks, a rescan).
  const nav = useRef(0);
  const unlisten = useRef<(() => void) | null>(null);
  // One scan at a time, whatever the button's state.
  const busy = useRef(false);
  const hideTimer = useRef<number | undefined>(undefined);
  // The sidebar shows a spinner while a scan runs.
  const scanningCb = useRef(onScanning);
  scanningCb.current = onScanning;
  useEffect(() => scanningCb.current?.(scanning), [scanning]);

  useEffect(() => {
    exploreApi.listDrives().then(
      (ds) => {
        setDrives(ds);
        // Preselect the first drive, so Scan works out of the box.
        setTarget(
          (t) =>
            t ??
            (ds[0] ? { path: ds[0].name, title: ds[0].name, sub: driveSub(ds[0]), driveTotal: ds[0].total } : null),
        );
      },
      (e) => setError(String(e)),
    );
    return () => {
      unlisten.current?.();
      window.clearTimeout(hideTimer.current);
    };
  }, []);

  function updatePrefs(p: ExcludePrefs) {
    setPrefs(p);
    saveExcludePrefs(p);
  }

  async function pickFolder() {
    const dir = await open({ directory: true });
    if (typeof dir === "string") {
      const base = dir.split(/[\\/]/).filter(Boolean).pop() ?? dir;
      setTarget({ path: dir, title: base, sub: dir, driveTotal: null });
      setHint(null);
    }
  }

  async function navigate(path: string) {
    const id = ++nav.current;
    setCurrent(path);
    try {
      const [kids, map] = await Promise.all([exploreApi.getChildren(path), exploreApi.getTreemap(path)]);
      if (id !== nav.current) return;
      setChildren(kids);
      setTiles(map);
    } catch (e) {
      if (id === nav.current) setError(String(e));
    }
  }

  async function runScan() {
    if (!target) {
      setHint("Pick a drive or folder first.");
      return;
    }
    if (busy.current) return;
    busy.current = true;
    const t = target;
    // Older navigations are stale now.
    nav.current++;
    setScanning(true);
    setError(null);
    window.clearTimeout(hideTimer.current);
    setProgress({ text: "", pct: 0 });
    let off: (() => void) | null = null;
    try {
      // Listening before the scan starts, so no progress event is missed.
      off = await exploreApi.onScanProgress((p) => {
        const text =
          `${p.files.toLocaleString()} files · ${humanSize(p.bytes)}` +
          (p.inaccessible ? ` · ${p.inaccessible} skipped` : "") +
          (p.excluded ? ` · ${p.excluded} excluded` : "");
        // Relative to the drive scanned; a picked folder has no total.
        const pct = t.driveTotal ? Math.min(100, (p.bytes / t.driveTotal) * 100) : 40;
        setProgress({ text, pct });
      });
      unlisten.current = off;
      const s = await exploreApi.scan(t.path, effectiveExcludes(prefs));
      setSummary(s);
      setProgress((p) => p && { ...p, pct: 100 });
      // Tree and treemap follow navigation; largest files and by-type are
      // whole-scan totals, computed once.
      const [lf, bt] = await Promise.all([
        exploreApi.getLargestFiles(50),
        exploreApi.getTypeBreakdown(),
        navigate(s.root_path),
      ]);
      setLargest(lf);
      setByType(bt);
    } catch (e) {
      setError(`Error: ${e}`);
    } finally {
      off?.();
      if (unlisten.current === off) unlisten.current = null;
      busy.current = false;
      setScanning(false);
      hideTimer.current = window.setTimeout(() => setProgress(null), 600);
    }
  }

  const reveal = (path: string) => void exploreApi.openInExplorer(path).catch((e) => setError(String(e)));
  const exclusionCount = effectiveExcludes(prefs).length;
  const maxChild = (children ?? []).reduce((m, c) => Math.max(m, c.size), 0);
  const shown = (children ?? []).slice(0, MAX_ROWS);
  const typeTotal = (byType ?? []).reduce((s, c) => s + c.bytes, 0);

  return (
    <div className="explore">
      <aside className="explore-side">
        <h2 className="sec">Drives</h2>
        <nav className="drives" aria-label="Drives">
          {drives.map((d) => {
            const on = target?.path === d.name;
            const used = d.total > 0 ? ((d.total - d.free) / d.total) * 100 : 0;
            return (
              <button
                key={d.name}
                className={`drive${on ? " active" : ""}`}
                aria-label={driveLabel(d.name)}
                aria-pressed={on}
                title={`${d.name}  —  ${driveSub(d)}`}
                onClick={() => {
                  setTarget({ path: d.name, title: d.name, sub: driveSub(d), driveTotal: d.total });
                  setHint(null);
                }}
              >
                <span className="drive-name">{driveLabel(d.name)}</span>
                <span className="drive-bar" aria-hidden="true">
                  <i className={used >= 90 ? "full" : undefined} style={{ width: `${used}%` }} />
                </span>
                <span className="drive-sub muted">
                  {humanSize(d.total - d.free)} of {humanSize(d.total)} used
                </span>
              </button>
            );
          })}
          <button
            className={`drive folder${target && target.driveTotal === null ? " active" : ""}`}
            aria-label="Choose folder"
            aria-pressed={!!target && target.driveTotal === null}
            onClick={() => void pickFolder().catch((e) => setError(String(e)))}
          >
            <span className="drive-name">
              <Icon name="folder" size={14} />{" "}
              {target && target.driveTotal === null ? target.title : "Choose a folder…"}
            </span>
          </button>
        </nav>

        <div className="target-sub muted">{hint ?? target?.sub ?? "Pick a drive or folder to scan"}</div>
        <button className="primary scan-btn" disabled={scanning} onClick={() => void runScan()}>
          Scan
        </button>

        {progress && (
          <div className="progress" role="status">
            <div className="bar">
              <div className="bar-fill" style={{ width: `${progress.pct}%` }} />
            </div>
            <div className="progress-text">{progress.text}</div>
          </div>
        )}
        {error && (
          <div className="error" role="alert">
            {error}
          </div>
        )}
        {summary && (
          <div className="scan-summary" data-testid="explore-summary">
            Scanned: <b>{humanSize(summary.total_bytes)}</b>
            <br />
            {summary.item_count.toLocaleString()} files
            <br />
            {summary.inaccessible > 0 && (
              <>
                {summary.inaccessible} folders inaccessible
                <br />
              </>
            )}
            {summary.excluded > 0 && (
              <>
                {summary.excluded.toLocaleString()} items excluded
                <br />
              </>
            )}
            Drive: {humanSize(summary.drive_free)} free / {humanSize(summary.drive_total)}
          </div>
        )}

        <details className="exclude">
          <summary>
            <span>Exclusions</span>
            {exclusionCount > 0 && <span className="exclude-count">{exclusionCount}</span>}
          </summary>
          <label className="exclude-toggle">
            <input
              type="checkbox"
              checked={prefs.system}
              onChange={(e) => updatePrefs({ ...prefs, system: e.target.checked })}
            />
            <span>Skip system files &amp; folders</span>
          </label>
          <label className="exclude-field-label" htmlFor="exclude-custom">
            Custom patterns
          </label>
          <textarea
            id="exclude-custom"
            className="exclude-custom"
            rows={4}
            spellCheck={false}
            placeholder={"One per line, e.g.\nnode_modules\n*.tmp\ncache*"}
            value={prefs.custom}
            onChange={(e) => updatePrefs({ ...prefs, custom: e.target.value })}
          />
          <div className="exclude-hint">
            Matches names anywhere. <code>*</code> and <code>?</code> wildcards. A whole drive takes a while and needs
            memory for every file it holds.
          </div>
        </details>
      </aside>

      <section className={`explore-content${summary ? "" : " before-scan"}`}>
        <nav className="breadcrumb" aria-label="Folder">
          {summary &&
            crumbs(summary.root_path, current).map((c, i) => (
              <span key={c.path}>
                {i > 0 && " › "}
                <button className="crumb" onClick={() => void navigate(c.path)}>
                  {c.label}
                </button>
              </span>
            ))}
        </nav>

        {!summary && !scanning && (
          <div className="explore-empty">Pick a drive or folder and press Scan to see what takes the space.</div>
        )}
        <div className="tree-panel" role="list" aria-label="Folder contents" hidden={!summary && !scanning}>
          {children && children.length === 0 && (
            <div className="row">
              <div className="name">(empty folder)</div>
            </div>
          )}
          {shown.map((c) => {
            const drillable = c.is_dir && c.child_count > 0;
            return (
              <div
                key={c.path}
                role="listitem"
                className={drillable ? "row clickable" : "row"}
                onClick={drillable ? () => void navigate(c.path) : undefined}
                onContextMenu={(e) => {
                  e.preventDefault();
                  reveal(c.path);
                }}
              >
                <div className="fill" style={{ width: `${percent(c.size, maxChild)}%` }} />
                <div className="name">
                  <Icon name={c.is_dir ? "folder" : "file"} size={14} /> {c.name}
                </div>
                <div className="size">{humanSize(c.size)}</div>
              </div>
            );
          })}
          {children && children.length > shown.length && (
            <div className="row">
              <div className="name">…and {(children.length - shown.length).toLocaleString()} smaller items</div>
            </div>
          )}
        </div>

        <div className="explore-bottom" hidden={!summary}>
          <Treemap items={tiles} onOpen={(p) => void navigate(p)} onReveal={reveal} />

          <section className="extras">
            <div className="tabs" role="tablist">
              <button
                role="tab"
                aria-selected={tab === "largest"}
                className={tab === "largest" ? "active" : ""}
                onClick={() => setTab("largest")}
              >
                Largest files
              </button>
              <button
                role="tab"
                aria-selected={tab === "bytype"}
                className={tab === "bytype" ? "active" : ""}
                onClick={() => setTab("bytype")}
              >
                By type
              </button>
            </div>
            {tab === "largest" && largest && (
              <div className="tabpane" role="tabpanel" aria-label="Largest files">
                {largest.length === 0 ? (
                  <div className="row">
                    <div className="name">No files</div>
                  </div>
                ) : (
                  largest.map((f) => (
                    <div
                      key={f.path}
                      className="row clickable"
                      title={f.path}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        reveal(f.path);
                      }}
                    >
                      <div className="name">
                        <Icon name="file" size={14} /> {f.name}
                      </div>
                      <div className="size">{humanSize(f.size)}</div>
                    </div>
                  ))
                )}
              </div>
            )}
            {tab === "bytype" && byType && (
              <div className="tabpane" role="tabpanel" aria-label="By type">
                {typeTotal === 0 ? (
                  <div className="row">
                    <div className="name">No files</div>
                  </div>
                ) : (
                  byType.map((c) => (
                    <div key={c.category} className="row">
                      <div className="fill" style={{ width: `${percent(c.bytes, typeTotal)}%` }} />
                      <div className="name">
                        {c.category} · {c.count.toLocaleString()} files
                      </div>
                      <div className="size">{humanSize(c.bytes)}</div>
                    </div>
                  ))
                )}
              </div>
            )}
          </section>
        </div>
      </section>
    </div>
  );
}
