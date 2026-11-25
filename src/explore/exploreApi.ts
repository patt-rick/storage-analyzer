// The Explore tab's backend calls. Field names are the Rust structs' own
// (snake_case: these types have no `rename_all`), exactly as the old
// storage-analyzer frontend used them.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface DriveInfo {
  name: string;
  total: number;
  free: number;
}
export interface ScanSummary {
  root_path: string;
  total_bytes: number;
  item_count: number;
  inaccessible: number;
  excluded: number;
  drive_total: number;
  drive_free: number;
}
export interface NodeView {
  name: string;
  path: string;
  size: number;
  is_dir: boolean;
  child_count: number;
}
export interface TreemapItem {
  name: string;
  path: string;
  size: number;
  is_dir: boolean;
}
export interface FileView {
  name: string;
  path: string;
  size: number;
}
export interface CategoryUsage {
  category: string;
  bytes: number;
  count: number;
}
export interface ScanProgress {
  files: number;
  bytes: number;
  inaccessible: number;
  excluded: number;
  done: boolean;
}

export const exploreApi = {
  listDrives: () => invoke<DriveInfo[]>("list_drives"),
  scan: (path: string, excludes: string[] = []) => invoke<ScanSummary>("scan", { path, excludes }),
  getChildren: (path: string) => invoke<NodeView[]>("get_children", { path }),
  getTreemap: (path: string) => invoke<TreemapItem[]>("get_treemap", { path }),
  getLargestFiles: (limit: number) => invoke<FileView[]>("get_largest_files", { limit }),
  getTypeBreakdown: () => invoke<CategoryUsage[]>("get_type_breakdown"),
  openInExplorer: (path: string) => invoke<void>("open_in_explorer", { path }),
  onScanProgress: (cb: (p: ScanProgress) => void): Promise<UnlistenFn> =>
    listen<ScanProgress>("scan-progress", (e) => cb(e.payload)),
};
