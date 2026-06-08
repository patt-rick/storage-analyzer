import type { NodeView } from "../api";
import { openInExplorer } from "../api";
import { humanSize, percent } from "../format";
import { navigateTo } from "../main";

export function renderTree(children: NodeView[]) {
  const host = document.getElementById("tree")!;
  host.innerHTML = "";
  if (children.length === 0) {
    host.innerHTML = `<div class="row"><div class="name">(empty folder)</div></div>`;
    return;
  }
  const max = children.reduce((m, c) => Math.max(m, c.size), 0);

  for (const c of children) {
    const drillable = c.is_dir && c.child_count > 0;
    const row = document.createElement("div");
    row.className = drillable ? "row clickable" : "row";
    row.innerHTML =
      `<div class="fill" style="width:${percent(c.size, max)}%"></div>` +
      `<div class="name">${c.is_dir ? "📁" : "📄"} ${escapeHtml(c.name)}</div>` +
      `<div class="size">${humanSize(c.size)}</div>`;
    if (drillable) {
      row.addEventListener("click", () => navigateTo(c.path));
    }
    row.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      openInExplorer(c.path);
    });
    host.appendChild(row);
  }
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
