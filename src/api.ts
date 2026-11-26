import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type GitBadge = "clean" | "dirty" | "noGit" | "unknown" | "notApplicable";
export type CandidateKind = "projectFolder" | "cache" | "docker" | "android";

/** One image or container a Docker row stands for. */
export interface DockerItem {
  id: string;
  /** Image tags (a dangling image: its short id), or a container's name. */
  labels: string[];
}

/** A Docker row's engine and exactly what the confirm dialog lists. */
export interface DockerRef {
  context: string;
  endpoint: string;
  items: DockerItem[];
}

export interface Candidate {
  id: string;
  kind: CandidateKind;
  path: string;
  folder: string;
  project: string;
  size: number | null;
  badge: GitBadge;
  lastTouched: number | null;
  eligible: boolean;
  reason: string | null;
  note: string | null;
  preTicked: boolean;
  tickReason: string | null;
  canonical: string;
  /** Docker rows only. */
  docker?: DockerRef | null;
}

export interface ScanResult {
  scanId: string;
  startedAt: number;
  finishedAt: number | null;
  candidates: Candidate[];
  skippedDirs: number;
  cancelled: boolean;
}

export interface Settings {
  roots: string[];
  nameExclusions: string[];
  pathExclusions: string[];
  ageDays: number;
  dryRun: boolean;
  /** Start Sweep in the tray when the user signs in to Windows. */
  autostart: boolean;
  /** Remind once the pre-ticked total reaches this many GB. */
  reminderGb: number;
  /** Move what Sweep deletes itself to the Recycle Bin instead. */
  recycle: boolean;
  /** Look for a new version once a day (installing always waits for the user). */
  autoUpdate: boolean;
}

/** A newer Sweep on GitHub. */
export interface UpdateInfo {
  version: string;
  notes: string | null;
}
export interface UpdateStatus {
  current: string;
  available: UpdateInfo | null;
}
export interface UpdateProgress {
  downloaded: number;
  total: number | null;
}

export type CleanOutcome =
  | { status: "freed"; bytes: number }
  /** Moved to the Recycle Bin: restorable; no space freed until it is emptied. */
  | { status: "recycled"; bytes: number }
  | { status: "partlyRecycled"; bytes: number; reason: string }
  | { status: "partial"; freed: number; reason: string }
  | { status: "failed"; reason: string }
  | { status: "skipped"; reason: string }
  /** `note`: what the size doesn't tell (a pnpm prune frees only what no project uses). */
  | { status: "dryRun"; bytes: number; note?: string };

export interface CleanItemResult {
  id: string;
  outcome: CleanOutcome;
}

/** One line of the clean log. `run`: which clean it was part of (absent before 1.0). */
export interface HistoryEntry {
  at: number;
  path: string;
  outcome: CleanOutcome;
  dryRun: boolean;
  run?: string;
}

/**
 * The clean log: the newest entries (newest first), and totals over every
 * line. `skipped`: lines that couldn't be read; `truncated`: older entries left out.
 */
export interface HistoryPage {
  entries: HistoryEntry[];
  skipped: number;
  truncated: boolean;
  /** Bytes real cleans freed. */
  freed: number;
  /** Bytes real cleans moved to the Recycle Bin. */
  binned: number;
}

/** A clean's outcomes, plus notes that didn't stop it (e.g. history not written). */
export interface CleanResponse {
  results: CleanItemResult[];
  notes: string[];
}

export interface CandidateFound {
  scanId: string;
  candidate: Candidate;
}
export interface CandidateSized {
  scanId: string;
  id: string;
  size: number;
  note: string | null;
}
export interface ScanDone {
  scanId: string;
  skippedDirs: number;
  cancelled: boolean;
}

/** What the backend is doing now (a reloaded page re-attaches to it). */
export interface Status {
  busy: "idle" | "scanning" | "cleaning" | "updating";
  /** The running scan's id, while scanning. */
  scanId: string | null;
  cleanDone: number;
  cleanTotal: number;
}

export const api = {
  scanStart: (scanId: string) => invoke<void>("scan_start", { scanId }),
  scanCancel: () => invoke<void>("scan_cancel"),
  scanStatus: () => invoke<Status>("scan_status"),
  getResults: () => invoke<ScanResult | null>("get_results"),
  clean: (scanId: string, ids: string[], dryRun: boolean, recycle: boolean) =>
    invoke<CleanResponse>("clean", { scanId, ids, dryRun, recycle }),
  /** Start no further item of the running clean. */
  cleanCancel: () => invoke<void>("clean_cancel"),
  getHistory: () => invoke<HistoryPage>("get_history"),
  updateStatus: () => invoke<UpdateStatus>("update_status"),
  /** The newer version, `null` when up to date; rejects with why a check failed. */
  updateCheck: () => invoke<UpdateInfo | null>("update_check"),
  /** Downloads and runs the installer, which ends Sweep and starts the new version. */
  updateInstall: () => invoke<void>("update_install"),
  getSettings: () => invoke<Settings>("get_settings"),
  setSettings: (settings: Settings) => invoke<void>("set_settings", { settings }),
  reveal: (path: string) => invoke<void>("open_in_explorer", { path }),
  listDrives: () => invoke<{ name: string; total: number; free: number }[]>("list_drives"),
};

const on =
  <T>(name: string) =>
  (cb: (payload: T) => void): Promise<UnlistenFn> =>
    listen<T>(name, (e) => cb(e.payload));

export const events = {
  onFound: on<CandidateFound>("candidate-found"),
  onSized: on<CandidateSized>("candidate-sized"),
  onDone: on<ScanDone>("scan-done"),
  onCleanProgress: on<CleanItemResult>("clean-progress"),
  /** A clean ended (sent to every page, also one reloaded mid-clean). */
  onCleanDone: on<null>("clean-done"),
  /** "Rescan now" was chosen in the tray while this window is open. */
  onRescanRequested: on<null>("rescan-requested"),
  /** `null`: no update (any earlier one was pulled). */
  onUpdateAvailable: on<UpdateInfo | null>("update-available"),
  onUpdateProgress: on<UpdateProgress>("update-progress"),
};
