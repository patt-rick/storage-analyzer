import { fireEvent, render } from "@testing-library/react";
import type { TreemapItem } from "./exploreApi";
import { Treemap } from "./Treemap";

/** A 2D context that records nothing but lets `draw` run. */
function stubCanvas() {
  const ctx = new Proxy({}, { get: () => () => {}, set: () => true });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(ctx as unknown as CanvasRenderingContext2D);
  vi.spyOn(HTMLCanvasElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 200, 100));
  for (const [k, v] of [["clientWidth", 200], ["clientHeight", 100]] as const) {
    Object.defineProperty(HTMLElement.prototype, k, { configurable: true, get: () => v });
  }
}

afterEach(() => {
  vi.restoreAllMocks();
  for (const k of ["clientWidth", "clientHeight"]) delete (HTMLElement.prototype as unknown as Record<string, unknown>)[k];
});

const items: TreemapItem[] = [
  { name: "big", path: "C:\\big", size: 300, is_dir: true },
  { name: "file.bin", path: "C:\\file.bin", size: 100, is_dir: false },
];

test("clicking a folder tile opens it; right-click reveals any tile; hover names it", () => {
  stubCanvas();
  const onOpen = vi.fn();
  const onReveal = vi.fn();
  const { getByLabelText } = render(<Treemap items={items} onOpen={onOpen} onReveal={onReveal} />);
  const canvas = getByLabelText("Treemap");
  // "big" takes the left three quarters (150 of 200 px); "file.bin" the rest.
  fireEvent.click(canvas, { clientX: 10, clientY: 10 });
  expect(onOpen).toHaveBeenCalledWith("C:\\big");
  fireEvent.click(canvas, { clientX: 190, clientY: 10 });
  expect(onOpen).toHaveBeenCalledTimes(1);
  fireEvent.contextMenu(canvas, { clientX: 190, clientY: 10 });
  expect(onReveal).toHaveBeenCalledWith("C:\\file.bin");
  fireEvent.mouseMove(canvas, { clientX: 10, clientY: 10 });
  expect(canvas.title).toMatch(/^big — /);
});

test("nothing is drawn or hit while the panel has no size (a hidden tab)", () => {
  const onOpen = vi.fn();
  const { getByLabelText } = render(<Treemap items={items} onOpen={onOpen} onReveal={vi.fn()} />);
  fireEvent.click(getByLabelText("Treemap"), { clientX: 10, clientY: 10 });
  expect(onOpen).not.toHaveBeenCalled();
});
