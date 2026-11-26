import type { Updater } from "./useUpdater";

/** Settings → App: the version and a "Check for updates" button with its answer. */
export function UpdateCheck({ updater }: { updater: Updater }) {
  const { current, available, phase } = updater;
  const answer =
    phase.kind === "checking"
      ? "Checking…"
      : phase.kind === "upToDate"
        ? "Sweep is up to date."
        : phase.kind === "error" && phase.during === "check"
          ? "Couldn't check for updates (offline, or GitHub didn't answer). Try again later."
          : available
            ? `Sweep ${available.version} is available: install it from the sidebar.`
            : "";
  return (
    <div className="set-row">
      <div className="set-text">
        <div>Sweep {current}</div>
        <div
          className="muted small"
          role="status"
          title={phase.kind === "error" && phase.during === "check" ? phase.message : undefined}
        >
          {answer}
        </div>
      </div>
      <button
        type="button"
        disabled={phase.kind === "checking" || phase.kind === "downloading"}
        onClick={updater.check}
      >
        Check for updates
      </button>
    </div>
  );
}
