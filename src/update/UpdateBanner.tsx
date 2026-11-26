import type { Updater } from "./useUpdater";

/**
 * In the sidebar, above Settings: a newer Sweep and its Install button.
 * `busy`: a scan or clean runs; installing waits (the backend refuses too).
 */
export function UpdateBanner({ updater, busy }: { updater: Updater; busy: boolean }) {
  const { available, phase } = updater;
  if (!available) return null;
  const downloading = phase.kind === "downloading";
  const failed = phase.kind === "error" && phase.during === "install";
  return (
    <div className="update-banner" role="status">
      <div className="update-text">
        {downloading
          ? `Updating to ${available.version}${phase.pct != null ? ` · ${phase.pct}%` : "…"}`
          : `Sweep ${available.version} is available`}
      </div>
      {failed && <div className="update-error">Update failed: {phase.message}</div>}
      {!downloading && (
        <button
          className="primary small"
          disabled={busy}
          title={busy ? "Install after the scan or clean finishes" : "Sweep closes, updates and opens again"}
          onClick={updater.install}
        >
          {failed ? "Retry" : "Install"}
        </button>
      )}
    </div>
  );
}
