import type { TreemapItem } from "./exploreApi";

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
  item: TreemapItem;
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

/** Past ~150 rectangles the rest are sub-pixel slivers (old behaviour). */
export const MAX_TILES = 150;

/** Squarified treemap (Bruls, Huizing, van Wijk), as the old Explore view drew it. */
export function squarify(items: TreemapItem[], space: Space): Rect[] {
  const data = items.filter((i) => i.size > 0).slice(0, MAX_TILES);
  const total = data.reduce((s, i) => s + i.size, 0);
  if (total <= 0 || data.length === 0 || space.w <= 0 || space.h <= 0) return [];
  const area = space.w * space.h;
  const scaled: Cell[] = data.map((item) => ({ item, area: (item.size / total) * area }));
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
  }
  const rh = sum / w; // row height
  let ox = x;
  for (const e of row) {
    const rw = e.area / rh;
    out.push({ x: ox, y, w: rw, h: rh, item: e.item });
    ox += rw;
  }
  return { x, y: y + rh, w, h: h - rh };
}

/** The tile under (x, y), in the canvas's own coordinates. */
export function hitTest(layout: Rect[], x: number, y: number): Rect | undefined {
  return layout.find((r) => x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h);
}

/** Shorten a label to fit `w` pixels (about 7 px a character). */
export function clip(s: string, w: number): string {
  const max = Math.floor(w / 7);
  return s.length > max ? s.slice(0, Math.max(1, max - 1)) + "…" : s;
}
