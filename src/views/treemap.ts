import type { TreemapItem } from "../api";
import { openInExplorer } from "../api";
import { humanSize } from "../format";
import { navigateTo } from "../main";

interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
  item: TreemapItem;
}
let layout: Rect[] = [];
let canvas: HTMLCanvasElement;

const MAX_TILES = 150;

const PALETTE = [
  "#7c6cff",
  "#ff6c8c",
  "#6cffb0",
  "#ffd16c",
  "#6cc6ff",
  "#c66cff",
  "#ff9a6c",
];

export function renderTreemap(items: TreemapItem[]) {
  canvas = document.getElementById("treemap") as HTMLCanvasElement;
  const rect = canvas.getBoundingClientRect();
  const dpr = window.devicePixelRatio || 1;
  canvas.width = Math.max(1, Math.floor(rect.width * dpr));
  canvas.height = Math.max(1, Math.floor(rect.height * dpr));
  const ctx = canvas.getContext("2d")!;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, rect.width, rect.height);

  // Items arrive sorted largest-first. Past ~150 rectangles the rest render as
  // sub-pixel slivers, so cap the layout for both clarity and speed.
  const data = items.filter((i) => i.size > 0).slice(0, MAX_TILES);
  layout = squarify(data, { x: 0, y: 0, w: rect.width, h: rect.height });

  layout.forEach((r, i) => {
    ctx.fillStyle = PALETTE[i % PALETTE.length];
    ctx.fillRect(r.x, r.y, r.w, r.h);
    ctx.strokeStyle = "rgba(0,0,0,.35)";
    ctx.strokeRect(r.x, r.y, r.w, r.h);
    if (r.w > 46 && r.h > 18) {
      ctx.fillStyle = "rgba(0,0,0,.8)";
      ctx.font = "11px system-ui";
      ctx.fillText(clip(r.item.name, r.w), r.x + 4, r.y + 13, r.w - 6);
      if (r.h > 32)
        ctx.fillText(humanSize(r.item.size), r.x + 4, r.y + 26, r.w - 6);
    }
  });

  if (layout.length === 0) {
    ctx.fillStyle = "#9a9ab0";
    ctx.font = "13px system-ui";
    ctx.fillText("Nothing to display", 12, 24);
  }

  canvas.onclick = (e) => {
    const hit = hitTest(e);
    if (hit?.item.is_dir) navigateTo(hit.item.path);
  };
  canvas.oncontextmenu = (e) => {
    e.preventDefault();
    const hit = hitTest(e);
    if (hit) openInExplorer(hit.item.path);
  };
  canvas.onmousemove = (e) => {
    const hit = hitTest(e);
    canvas.title = hit ? `${hit.item.name} — ${humanSize(hit.item.size)}` : "";
  };
}

function hitTest(e: MouseEvent): Rect | undefined {
  const b = canvas.getBoundingClientRect();
  const x = e.clientX - b.left,
    y = e.clientY - b.top;
  return layout.find(
    (r) => x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h,
  );
}

function clip(s: string, w: number): string {
  const max = Math.floor(w / 7);
  return s.length > max ? s.slice(0, Math.max(1, max - 1)) + "…" : s;
}

interface Cell {
  item: TreemapItem;
  area: number;
}
interface Space {
  x: number;
  y: number;
  w: number;
  h: number;
}

// Squarified treemap (Bruls, Huizing, van Wijk).
function squarify(items: TreemapItem[], space: Space): Rect[] {
  const total = items.reduce((s, i) => s + i.size, 0);
  if (total <= 0 || items.length === 0) return [];
  const area = space.w * space.h;
  const scaled: Cell[] = items.map((item) => ({
    item,
    area: (item.size / total) * area,
  }));
  const out: Rect[] = [];
  let { x, y, w, h } = space;
  let row: Cell[] = [];

  const worst = (r: Cell[], side: number) => {
    const sum = r.reduce((s, e) => s + e.area, 0);
    const max = Math.max(...r.map((e) => e.area));
    const min = Math.min(...r.map((e) => e.area));
    const s2 = sum * sum;
    const side2 = side * side;
    return Math.max((side2 * max) / s2, s2 / (side2 * min));
  };

  let i = 0;
  while (i < scaled.length) {
    const side = Math.min(w, h);
    const next = scaled[i];
    if (row.length === 0 || worst([...row, next], side) <= worst(row, side)) {
      row.push(next);
      i++;
    } else {
      ({ x, y, w, h } = layoutRow(row, { x, y, w, h }, out));
      row = [];
    }
  }
  if (row.length) layoutRow(row, { x, y, w, h }, out);
  return out;
}

function layoutRow(row: Cell[], space: Space, out: Rect[]): Space {
  const sum = row.reduce((s, e) => s + e.area, 0);
  const { x, y, w, h } = space;
  if (w >= h) {
    const rw = sum / h; // column width
    let oy = y;
    for (const e of row) {
      const rh = e.area / rw;
      out.push({ x, y: oy, w: rw, h: rh, item: e.item });
      oy += rh;
    }
    return { x: x + rw, y, w: w - rw, h };
  } else {
    const rh = sum / w; // row height
    let ox = x;
    for (const e of row) {
      const rw = e.area / rh;
      out.push({ x: ox, y, w: rw, h: rh, item: e.item });
      ox += rw;
    }
    return { x, y: y + rh, w, h: h - rh };
  }
}
