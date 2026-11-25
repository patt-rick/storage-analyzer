// Explore's scan exclusions, as the old storage analyzer kept them (same
// localStorage keys, so an earlier choice carries over).

/** Common Windows system files and folders, skipped when the toggle is on. */
export const SYSTEM_EXCLUDES = [
  "$Recycle.Bin",
  "$RECYCLE.BIN",
  "System Volume Information",
  "$WinREAgent",
  "Config.Msi",
  "Recovery",
  "pagefile.sys",
  "hiberfil.sys",
  "swapfile.sys",
  "DumpStack.log.tmp",
];

export const EXCLUDE_KEYS = {
  system: "sa.exclude.system",
  custom: "sa.exclude.custom",
};

export interface ExcludePrefs {
  system: boolean;
  custom: string;
}

/** Stored prefs; the system toggle is on unless turned off before. */
export function loadExcludePrefs(): ExcludePrefs {
  const sys = localStorage.getItem(EXCLUDE_KEYS.system);
  return { system: sys === null ? true : sys === "1", custom: localStorage.getItem(EXCLUDE_KEYS.custom) ?? "" };
}

export function saveExcludePrefs(p: ExcludePrefs) {
  localStorage.setItem(EXCLUDE_KEYS.system, p.system ? "1" : "0");
  localStorage.setItem(EXCLUDE_KEYS.custom, p.custom);
}

/** The custom box as patterns: split on newlines or commas, trimmed, blanks dropped. */
export function customPatterns(text: string): string[] {
  return text
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter(Boolean);
}

/** The full list sent with a scan. */
export function effectiveExcludes(p: ExcludePrefs): string[] {
  return [...(p.system ? SYSTEM_EXCLUDES : []), ...customPatterns(p.custom)];
}
