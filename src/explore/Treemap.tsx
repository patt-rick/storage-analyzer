import { useEffect, useRef } from "react";
import { humanSize } from "../format";
import type { TreemapItem } from "./exploreApi";
import { clip, hitTest, squarify, type Rect } from "./squarify";

// Muted Discord-style palette: saturated enough to read, never neon-bright.
const PALETTE = ["#5865f2", "#3ba55c", "#e0a23c", "#4a9eda", "#b06fd6", "#d96f6f", "#58b9b0"];
const FONT = '"gg sans", "Segoe UI", system-ui, sans-serif';

/**
 * The folder's children as a squarified treemap on a canvas. Click a folder
 * tile to open it, right-click any tile to reveal it, hover for name and size.
 * Redraws from the last items whenever the panel's size changes (also when a
 * hidden tab is shown again).
 */
export function Treemap(props: {
  items: TreemapItem[];
  onOpen: (path: string) => void;
  onReveal: (path: string) => void;
}) {
  const panel = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const layout = useRef<Rect[]>([]);
  const items = useRef(props.items);
  items.current = props.items;

  const draw = () => {
    const c = canvas.current;
    const p = panel.current;
    if (!c || !p) return;
    const w = p.clientWidth;
    const h = p.clientHeight;
    // Hidden (0×0): keep the items, draw when shown.
    if (w === 0 || h === 0) return;
    const ctx = c.getContext("2d");
    if (!ctx) return;
    const dpr = window.devicePixelRatio || 1;
    c.width = Math.max(1, Math.floor(w * dpr));
    c.height = Math.max(1, Math.floor(h * dpr));
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    layout.current = squarify(items.current, { x: 0, y: 0, w, h });
    layout.current.forEach((r, i) => {
      ctx.fillStyle = PALETTE[i % PALETTE.length];
      ctx.fillRect(r.x, r.y, r.w, r.h);
      // Seams in the panel colour so tiles read as inset cards.
      ctx.strokeStyle = "rgba(43,45,49,.85)";
      ctx.lineWidth = 1;
      ctx.strokeRect(r.x + 0.5, r.y + 0.5, r.w - 1, r.h - 1);
      if (r.w > 46 && r.h > 18) {
        ctx.fillStyle = "rgba(255,255,255,.95)";
        ctx.font = `600 11px ${FONT}`;
        ctx.fillText(clip(r.item.name, r.w), r.x + 5, r.y + 14, r.w - 8);
        if (r.h > 32) {
          ctx.fillStyle = "rgba(255,255,255,.7)";
          ctx.fillText(humanSize(r.item.size), r.x + 5, r.y + 27, r.w - 8);
        }
      }
    });
    if (layout.current.length === 0) {
      ctx.fillStyle = "#949ba4";
      ctx.font = `13px ${FONT}`;
      ctx.fillText("Nothing to display", 12, 24);
    }
  };
  const drawRef = useRef(draw);
  drawRef.current = draw;

  useEffect(() => drawRef.current(), [props.items]);
  useEffect(() => {
    const p = panel.current;
    if (!p || typeof ResizeObserver === "undefined") return;
    // The panel, not the canvas: resizing the canvas mustn't re-trigger it.
    const ro = new ResizeObserver(() => drawRef.current());
    ro.observe(p);
    return () => ro.disconnect();
  }, []);

  const at = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const b = e.currentTarget.getBoundingClientRect();
    return hitTest(layout.current, e.clientX - b.left, e.clientY - b.top);
  };

  return (
    <div className="treemap-panel" ref={panel}>
      <canvas
        ref={canvas}
        className="treemap"
        aria-label="Treemap"
        onClick={(e) => {
          const hit = at(e);
          if (hit?.item.is_dir) props.onOpen(hit.item.path);
        }}
        onContextMenu={(e) => {
          e.preventDefault();
          const hit = at(e);
          if (hit) props.onReveal(hit.item.path);
        }}
        onMouseMove={(e) => {
          const hit = at(e);
          e.currentTarget.title = hit ? `${hit.item.name} — ${humanSize(hit.item.size)}` : "";
        }}
      />
    </div>
  );
}
