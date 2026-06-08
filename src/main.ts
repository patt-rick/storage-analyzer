import { open } from "@tauri-apps/plugin-dialog";
import * as api from "./api";
import { app } from "./state";
import { humanSize } from "./format";
import { renderTree } from "./views/tree";
import { renderTreemap } from "./views/treemap";
import { renderLargest } from "./views/largest";
import { renderByType } from "./views/bytype";

const $ = (id: string) => document.getElementById(id)!;
let pickedFolder = "";

async function loadDrives() {
  const drives = await api.listDrives();
  const sel = $("drive-select") as HTMLSelectElement;
  sel.innerHTML = drives
    .map(
      (d) =>
        `<option value="${d.name}">${d.name}  (${humanSize(d.free)} free / ${humanSize(d.total)})</option>`,
    )
    .join("");
}

$("pick-folder").addEventListener("click", async () => {
  const dir = await open({ directory: true });
  if (typeof dir === "string") {
    pickedFolder = dir;
    ($("scan-btn") as HTMLButtonElement).textContent = `Scan ${dir}`;
  }
});

$("scan-btn").addEventListener("click", async () => {
  const target = pickedFolder || ($("drive-select") as HTMLSelectElement).value;
  if (!target) {
    $("summary").textContent = "Pick a drive or folder first.";
    return;
  }
  await runScan(target);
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
      (p.inaccessible ? ` · ${p.inaccessible} skipped` : "");
    const driveTotal = app.summary?.drive_total ?? 0;
    fill.style.width = driveTotal
      ? `${Math.min(100, (p.bytes / driveTotal) * 100)}%`
      : "40%";
  });

  try {
    const summary = await api.scan(target);
    app.summary = summary;
    app.currentPath = summary.root_path;
    fill.style.width = "100%";
    $("summary").innerHTML =
      `Scanned: <b>${humanSize(summary.total_bytes)}</b><br>` +
      `${summary.item_count.toLocaleString()} files<br>` +
      (summary.inaccessible
        ? `${summary.inaccessible} folders inaccessible<br>`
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

loadDrives();
