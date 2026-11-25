import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type GitBadge = "clean" | "dirty" | "noGit" | "unknown" | "notApplicable";
export type CandidateKind = "projectFolder" | "cache";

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
}

export type CleanOutcome =
  | { status: "freed"; bytes: number }
  | { status: "partial"; freed: number; reason: string }
  | { status: "failed"; reason: string }
  | { status: "skipped"; reason: string }
  /** `note`: what the size doesn't tell (a pnpm prune frees only what no project uses). */
  | { status: "dryRun"; bytes: number; note?: string };

export interface CleanItemResult {
  id: string;
  outcome: CleanOutcome;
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
  busy: "idle" | "scanning" | "cleaning";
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
  clean: (scanId: string, ids: string[], dryRun: boolean) =>
    invoke<CleanResponse>("clean", { scanId, ids, dryRun }),
  /** Start no further item of the running clean; with `close`, close Sweep once it ends. */
  cleanCancel: (close: boolean) => invoke<void>("clean_cancel", { close }),
  getSettings: () => invoke<Settings>("get_settings"),
  setSettings: (settings: Settings) => invoke<void>("set_settings", { settings }),
  reveal: (path: string) => invoke<void>("open_in_explorer", { path }),
  listDrives: () => invoke<{ name: string; total: number; free: number }[]>("list_drives"),
};

const on =
  <T,>(name: string) =>
  (cb: (payload: T) => void): Promise<UnlistenFn> =>
    listen<T>(name, (e) => cb(e.payload));

export const events = {
  onFound: on<CandidateFound>("candidate-found"),
  onSized: on<CandidateSized>("candidate-sized"),
  onDone: on<ScanDone>("scan-done"),
  onCleanProgress: on<CleanItemResult>("clean-progress"),
  /** A clean ended (sent to every page, also one reloaded mid-clean). */
  onCleanDone: on<null>("clean-done"),
  /** The window refused to close because a clean is running. */
  onCloseBlocked: on<null>("close-blocked"),
};