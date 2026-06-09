import { open } from "@tauri-apps/plugin-dialog";
import { getCurrentWindow } from "@tauri-apps/api/window";
import * as api from "./api";
import type { DriveInfo } from "./api";
import { app } from "./state";
import { humanSize } from "./format";
import { renderTree } from "./views/tree";
import { renderTreemap } from "./views/treemap";
import { renderLargest } from "./views/largest";
import { renderByType } from "./views/bytype";

const $ = (id: string) => document.getElementById(id)!;

// Scan target: a drive mount point ("C:\\") or a picked folder path.
let selectedTarget = "";

// ---------- Exclusions ----------
// Common Windows system files/folders, applied when "Skip system files &
// folders" is on. Matched case-insensitively by name during the scan.
const SYSTEM_EXCLUDES = [
  "$Recycle.Bin",
  "$RECYCLE.BIN",
  "System Volume Information",
  "$WinREAgent",
  "Config.Msi",
  "Recovery",
  "pagefile.sys",
  "hiberfil.sys",
  "swapfile.sys",
  "DumpStack.log.tmp",
];

const EXCLUDE_KEYS = {
  system: "sa.exclude.system",
  custom: "sa.exclude.custom",
};

const systemBox = $("exclude-system") as HTMLInputElement;
const customBox = $("exclude-custom") as HTMLTextAreaElement;

function loadExcludePrefs() {
  const sys = localStorage.getItem(EXCLUDE_KEYS.system);
  systemBox.checked = sys === null ? true : sys === "1";
  customBox.value = localStorage.getItem(EXCLUDE_KEYS.custom) ?? "";
  updateExcludeCount();
}

function saveExcludePrefs() {
  localStorage.setItem(EXCLUDE_KEYS.system, systemBox.checked ? "1" : "0");
  localStorage.setItem(EXCLUDE_KEYS.custom, customBox.value);
}

// Parse the custom textarea into trimmed, non-empty patterns (newline or comma).
function customPatterns(): string[] {
  return customBox.value
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter(Boolean);
}

// The full pattern list sent to the backend for the next scan.
function effectiveExcludes(): string[] {
  const out = systemBox.checked ? [...SYSTEM_EXCLUDES] : [];
  out.push(...customPatterns());
  return out;
}

function updateExcludeCount() {
  const n = effectiveExcludes().length;
  $("exclude-count").textContent = n ? String(n) : "";
}

systemBox.addEventListener("change", () => {
  saveExcludePrefs();
  updateExcludeCount();
});
customBox.addEventListener("input", () => {
  saveExcludePrefs();
  updateExcludeCount();
});

// ---------- Window controls (frameless title bar) ----------
const win = getCurrentWindow();
$("win-min").addEventListener("click", () => win.minimize());
$("win-max").addEventListener("click", () => win.toggleMaximize());
$("win-close").addEventListener("click", () => win.close());

// ---------- Drive rail ----------
function driveLabel(name: string): string {
  // "C:\\" -> "C:", fall back to first two chars.
  const m = name.match(/^([A-Za-z]:)/);
  return m ? m[1] : name.replace(/[\\/]+$/, "").slice(0, 2) || name;
}

function setTarget(name: string, title: string, sub: string, pill?: HTMLElement) {
  selectedTarget = name;
  $("target-name").textContent = title;
  $("target-sub").textContent = sub;
  document
    .querySelectorAll(".rail-pill")
    .forEach((p) => p.classList.remove("active"));
  pill?.classList.add("active");
}

async function loadDrives() {
  const drives = await api.listDrives();
  const rail = $("drive-rail");
  rail.innerHTML = "";
  drives.forEach((d: DriveInfo, i) => {
    const pill = document.createElement("button");
    pill.className = "rail-pill";
    pill.textContent = driveLabel(d.name);
    pill.title = `${d.name}  —  ${humanSize(d.free)} free / ${humanSize(d.total)}`;
    pill.addEventListener("click", () =>
      setTarget(
        d.name,
        d.name,
        `${humanSize(d.free)} free / ${humanSize(d.total)}`,
        pill,
      ),
    );
    rail.appendChild(pill);
    // Preselect the first drive so Scan works out of the box.
    if (i === 0)
      setTarget(
        d.name,
        d.name,
        `${humanSize(d.free)} free / ${humanSize(d.total)}`,
        pill,
      );
  });
}

$("pick-folder").addEventListener("click", async () => {
  const dir = await open({ directory: true });
  if (typeof dir === "string") {
    const base = dir.split(/[\\/]/).filter(Boolean).pop() ?? dir;
    setTarget(dir, base, dir, $("pick-folder"));
  }
});

$("scan-btn").addEventListener("click", async () => {
  if (!selectedTarget) {
    $("target-sub").textContent = "Pick a drive or folder first.";
    return;
  }
  await runScan(selectedTarget);
});

async function runScan(target: string) {
  const prog = $("progress");
  const fill = $("bar-fill");
  const scanBtn = $("scan-btn") as HTMLButtonElement;
  prog.hidden = false;
  scanBtn.disabled = true;
  fill.style.width = "0%";

  const unlisten = await api.onScanProgress((p) => {
    $("progress-text").textContent =
      `${p.files.toLocaleString()} files · ${humanSize(p.bytes)}` +
      (p.inaccessible ? ` · ${p.inaccessible} skipped` : "") +
      (p.excluded ? ` · ${p.excluded} excluded` : "");
    const driveTotal = app.summary?.drive_total ?? 0;
    fill.style.width = driveTotal
      ? `${Math.min(100, (p.bytes / driveTotal) * 100)}%`
      : "40%";
  });

  try {
    const summary = await api.scan(target, effectiveExcludes());
    app.summary = summary;
    app.currentPath = summary.root_path;
    fill.style.width = "100%";
    $("summary").innerHTML =
      `Scanned: <b>${humanSize(summary.total_bytes)}</b><br>` +
      `${summary.item_count.toLocaleString()} files<br>` +
      (summary.inaccessible
        ? `${summary.inaccessible} folders inaccessible<br>`
        : "") +
      (summary.excluded
        ? `${summary.excluded.toLocaleString()} items excluded<br>`
        : "") +
      `Drive: ${humanSize(summary.drive_free)} free / ${humanSize(summary.drive_total)}`;
    // Tree/treemap are per-folder; largest-files and by-type are whole-scan
    // totals that never change after a scan, so compute them once here.
    await Promise.all([refreshViews(), renderGlobalPanels()]);
  } catch (e) {
    $("progress-text").textContent = `Error: ${e}`;
  } finally {
    unlisten();
    scanBtn.disabled = false;
    setTimeout(() => (prog.hidden = true), 600);
  }
}

export async function navigateTo(path: string) {
  app.currentPath = path;
  await refreshViews();
}

// Per-folder views, refreshed on every navigation.
async function refreshViews() {
  renderBreadcrumb();
  const [children, treemap] = await Promise.all([
    api.getChildren(app.currentPath),
    api.getTreemap(app.currentPath),
  ]);
  renderTree(children);
  renderTreemap(treemap);
}

// Whole-scan panels, computed once per scan.
async function renderGlobalPanels() {
  const [largest, byType] = await Promise.all([
    api.getLargestFiles(50),
    api.getTypeBreakdown(),
  ]);
  renderLargest(largest);
  renderByType(byType);
}

function renderBreadcrumb() {
  const root = app.summary?.root_path ?? "";
  const el = $("breadcrumb");
  if (!app.currentPath) {
    el.textContent = "";
    return;
  }
  const rel = app.currentPath.slice(root.length).split(/[\\/]/).filter(Boolean);
  let acc = root;
  const parts = [
    `<span data-path="${escapeAttr(root)}">${escapeHtml(root)}</span>`,
  ];
  for (const seg of rel) {
    acc = `${acc}\\${seg}`;
    parts.push(`<span data-path="${escapeAttr(acc)}">${escapeHtml(seg)}</span>`);
  }
  el.innerHTML = parts.join(" › ");
  el.querySelectorAll<HTMLElement>("span").forEach((s) =>
    s.addEventListener("click", () => navigateTo(s.dataset.path!)),
  );
}

const HTML_ESCAPES: Record<string, string> = {
  "&": "&amp;",
  "<": "&lt;",
  ">": "&gt;",
  '"': "&quot;",
};
function escapeHtml(s: string): string {
  return s.replace(/[&<>"]/g, (c) => HTML_ESCAPES[c]);
}
function escapeAttr(s: string): string {
  return s.replace(/"/g, "&quot;");
}

// tab switching
document.querySelectorAll<HTMLElement>(".tabs button").forEach((b) =>
  b.addEventListener("click", () => {
    document
      .querySelectorAll(".tabs button")
      .forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    const tab = b.dataset.tab;
    $("tab-largest").hidden = tab !== "largest";
    $("tab-bytype").hidden = tab !== "bytype";
  }),
);

// redraw treemap on resize (debounced)
let resizeTimer: number | undefined;
window.addEventListener("resize", () => {
  window.clearTimeout(resizeTimer);
  resizeTimer = window.setTimeout(() => {
    if (app.currentPath) api.getTreemap(app.currentPath).then(renderTreemap);
  }, 150);
});

loadExcludePrefs();
loadDrives();
