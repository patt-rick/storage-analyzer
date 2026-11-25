import { customPatterns, effectiveExcludes, EXCLUDE_KEYS, loadExcludePrefs, saveExcludePrefs, SYSTEM_EXCLUDES } from "./exclusions";

beforeEach(() => localStorage.clear());

test("custom patterns split on newlines and commas, blanks dropped", () => {
  expect(customPatterns(" node_modules ,*.tmp\n\n cache* ,, ")).toEqual(["node_modules", "*.tmp", "cache*"]);
  expect(customPatterns("")).toEqual([]);
});

test("the system list is on by default and the old keys are kept", () => {
  expect(loadExcludePrefs()).toEqual({ system: true, custom: "" });
  saveExcludePrefs({ system: false, custom: "a,b" });
  expect(localStorage.getItem(EXCLUDE_KEYS.system)).toBe("0");
  expect(localStorage.getItem("sa.exclude.custom")).toBe("a,b");
  expect(loadExcludePrefs()).toEqual({ system: false, custom: "a,b" });
});

test("the effective list is the system list plus the custom patterns", () => {
  expect(effectiveExcludes({ system: true, custom: "x" })).toEqual([...SYSTEM_EXCLUDES, "x"]);
  expect(effectiveExcludes({ system: false, custom: "" })).toEqual([]);
});
