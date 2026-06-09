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

export const listDrives = () => invoke<DriveInfo[]>("list_drives");
export const scan = (path: string, excludes: string[] = []) =>
  invoke<ScanSummary>("scan", { path, excludes });
export const getChildren = (path: string) =>
  invoke<NodeView[]>("get_children", { path });
export const getTreemap = (path: string) =>
  invoke<TreemapItem[]>("get_treemap", { path });
export const getLargestFiles = (limit: number) =>
  invoke<FileView[]>("get_largest_files", { limit });
export const getTypeBreakdown = () =>
  invoke<CategoryUsage[]>("get_type_breakdown");
export const openInExplorer = (path: string) =>
  invoke<void>("open_in_explorer", { path });

export function onScanProgress(
  cb: (p: ScanProgress) => void,
): Promise<UnlistenFn> {
  return listen<ScanProgress>("scan-progress", (e) => cb(e.payload));
}
