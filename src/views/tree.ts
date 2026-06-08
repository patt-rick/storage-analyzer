import type { NodeView } from "../api";
import { openInExplorer } from "../api";
import { humanSize, percent } from "../format";
import { navigateTo } from "../main";

// Children arrive sorted largest-first; rendering more than this into the DOM
// hurts responsiveness and the tail is negligible by size anyway.
const MAX_ROWS = 500;

export function renderTree(children: NodeView[]) {
  const host = document.getElementById("tree")!;
  host.innerHTML = "";
  if (children.length === 0) {
    host.innerHTML = `<div class="row"><div class="name">(empty folder)</div></div>`;
    return;
  }
  const max = children.reduce((m, c) => Math.max(m, c.size), 0);
  const shown = children.slice(0, MAX_ROWS);

  for (const c of shown) {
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

  const hidden = children.length - shown.length;
  if (hidden > 0) {
    const more = document.createElement("div");
    more.className = "row";
    more.innerHTML = `<div class="name">…and ${hidden.toLocaleString()} smaller items</div>`;
    host.appendChild(more);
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
