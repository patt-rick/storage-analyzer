import type { CategoryUsage } from "../api";
import { humanSize, percent } from "../format";

export function renderByType(cats: CategoryUsage[]) {
  const host = document.getElementById("tab-bytype")!;
  const total = cats.reduce((s, c) => s + c.bytes, 0);
  if (total === 0) {
    host.innerHTML = "<div class='row'><div class='name'>No files</div></div>";
    return;
  }
  host.innerHTML = cats
    .map(
      (c) =>
        `<div class="row"><div class="fill" style="width:${percent(c.bytes, total)}%"></div>` +
        `<div class="name">${c.category} · ${c.count.toLocaleString()} files</div>` +
        `<div class="size">${humanSize(c.bytes)}</div></div>`,
    )
    .join("");
}
