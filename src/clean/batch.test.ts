import { createBatcher, applySized } from "./batch";
import { cand } from "./testData";

test("batches pushes and applies once per window", () => {
  vi.useFakeTimers();
  const apply = vi.fn();
  const b = createBatcher<number>(apply, 100);
  b.push(1);
  b.push(2);
  b.push(3);
  expect(apply).not.toHaveBeenCalled();
  vi.advanceTimersByTime(100);
  expect(apply).toHaveBeenCalledTimes(1);
  expect(apply).toHaveBeenCalledWith([1, 2, 3]);
  b.push(4);
  b.flush();
  expect(apply).toHaveBeenLastCalledWith([4]);
  b.dispose();
  vi.useRealTimers();
});

test("applySized sets sizes and notes by id", () => {
  const r = {
    scanId: "s",
    startedAt: 0,
    finishedAt: null,
    skippedDirs: 0,
    cancelled: false,
    candidates: [cand({ id: "a", size: null }), cand({ id: "b", size: null })],
  };
  const next = applySized(r, [{ scanId: "s", id: "b", size: 42, note: "n" }]);
  expect(next.candidates[1].size).toBe(42);
  expect(next.candidates[1].note).toBe("n");
  expect(next.candidates[0].size).toBeNull();
});