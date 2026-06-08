import type { FileView } from "../api";
import { openInExplorer } from "../api";
import { humanSize } from "../format";

const HTML_ESCAPES: Record<string, string> = {
  "&": "&amp;",
  "<": "&lt;",
  ">": "&gt;",
  '"': "&quot;",
};

export function renderLargest(files: FileView[]) {
  const host = document.getElementById("tab-largest")!;
  if (files.length === 0) {
    host.innerHTML = "<div class='row'><div class='name'>No files</div></div>";
    return;
  }
  host.innerHTML = files
    .map(
      (f) =>
        `<div class="row clickable" data-path="${escapeAttr(f.path)}">` +
        `<div class="name">📄 ${escapeHtml(f.name)}</div>` +
        `<div class="size">${humanSize(f.size)}</div></div>`,
    )
    .join("");
  host.querySelectorAll<HTMLElement>(".row").forEach((r) =>
    r.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      openInExplorer(r.dataset.path!);
    }),
  );
}

function escapeHtml(s: string) {
  return s.replace(/[&<>"]/g, (c) => HTML_ESCAPES[c]);
}
function escapeAttr(s: string) {
  return s.replace(/"/g, "&quot;");
}
