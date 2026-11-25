import { clip, hitTest, MAX_TILES, squarify } from "./squarify";
import type { TreemapItem } from "./exploreApi";

const item = (name: string, size: number): TreemapItem => ({ name, path: `C:\\${name}`, size, is_dir: true });
const space = { x: 0, y: 0, w: 400, h: 300 };

test("tiles fill the space in proportion to size, without leaving it", () => {
  const items = [item("a", 600), item("b", 300), item("c", 100)];
  const rects = squarify(items, space);
  expect(rects.map((r) => r.item.name)).toEqual(["a", "b", "c"]);
  const area = (n: string) => {
    const r = rects.find((x) => x.item.name === n)!;
    return r.w * r.h;
  };
  expect(area("a") / (400 * 300)).toBeCloseTo(0.6, 5);
  expect(area("b") / (400 * 300)).toBeCloseTo(0.3, 5);
  expect(rects.reduce((s, r) => s + r.w * r.h, 0)).toBeCloseTo(400 * 300, 3);
  for (const r of rects) {
    expect(r.x).toBeGreaterThanOrEqual(-1e-6);
    expect(r.y).toBeGreaterThanOrEqual(-1e-6);
    expect(r.x + r.w).toBeLessThanOrEqual(400 + 1e-6);
    expect(r.y + r.h).toBeLessThanOrEqual(300 + 1e-6);
  }
});

test("empty, zero-sized and oversized inputs", () => {
  expect(squarify([], space)).toEqual([]);
  expect(squarify([item("z", 0)], space)).toEqual([]);
  expect(squarify([item("a", 5)], { x: 0, y: 0, w: 0, h: 0 })).toEqual([]);
  const many = Array.from({ length: 400 }, (_, i) => item(`f${i}`, 1000 - i));
  expect(squarify(many, space)).toHaveLength(MAX_TILES);
});

test("hit test finds the tile under a point", () => {
  const rects = squarify([item("a", 1), item("b", 1)], { x: 0, y: 0, w: 200, h: 100 });
  const a = rects.find((r) => r.item.name === "a")!;
  expect(hitTest(rects, a.x + 1, a.y + 1)?.item.name).toBe("a");
  expect(hitTest(rects, 500, 500)).toBeUndefined();
});

test("labels are clipped to the tile", () => {
  expect(clip("node_modules", 200)).toBe("node_modules");
  expect(clip("node_modules", 49)).toBe("node_m…");
});
