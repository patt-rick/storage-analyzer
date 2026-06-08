import type { ScanSummary } from "./api";

export const app = {
  summary: null as ScanSummary | null,
  currentPath: "" as string, // folder currently shown in tree/treemap
};
