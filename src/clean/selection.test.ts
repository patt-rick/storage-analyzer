import { initialSelection, toggle, setMany, selectedBytes } from "./selection";
import { cand } from "./testData";

const a = cand({ id: "a", preTicked: true, size: 10 });
const b = cand({ id: "b", preTicked: false, size: 20 });
const x = cand({ id: "x", eligible: false, preTicked: true, size: 99 });

test("initial selection is the eligible pre-ticked items", () => {
  expect([...initialSelection([a, b, x])]).toEqual(["a"]);
});

test("ineligible items can't be ticked", () => {
  expect(toggle(new Set(), x).has("x")).toBe(false);
  expect(toggle(new Set(), b).has("b")).toBe(true);
  expect(toggle(new Set(["a"]), a).has("a")).toBe(false);
});

test("setMany only touches eligible items", () => {
  expect([...setMany(new Set(), [a, b, x], true)].sort()).toEqual(["a", "b"]);
  expect([...setMany(new Set(["a", "b"]), [a, b, x], false)]).toEqual([]);
});

test("selectedBytes sums selected sizes", () => {
  expect(selectedBytes(new Set(["a", "b"]), [a, b, x])).toBe(30);
});