import { useEffect, useId } from "react";
import type { Candidate } from "../api";
import { humanSize } from "../format";
import { groupCandidates } from "./grouping";

interface Props {
  items: Candidate[];
  dryRun: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

export function ConfirmDialog({ items, dryRun, onConfirm, onCancel }: Props) {
  const headingId = useId();
  const total = items.reduce((s, c) => s + (c.size ?? 0), 0);
  const unmeasured = items.filter((c) => c.size == null).length;
  const kinds = groupCandidates(items, "kind");
  const n = items.length;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);

  return (
    <div className="modal-backdrop">
      <div className="modal" role="dialog" aria-modal="true" aria-labelledby={headingId}>
        <h2 id={headingId}>
          {dryRun ? "Dry run" : "Reclaim"} {humanSize(total)}
          {unmeasured > 0 && ` (${unmeasured} not yet measured)`}
        </h2>
        <p>
          {n} {n === 1 ? "folder" : "folders"}{" "}
          {dryRun
            ? "will be checked; nothing will be deleted."
            : "will be permanently deleted. They can be rebuilt, but not restored."}
        </p>
        <ul>
          {kinds.map((g) => (
            <li key={g.key}>{`${g.label}: ${g.candidates.length} · ${humanSize(g.total)}`}</li>
          ))}
        </ul>
        <div className="modal-actions">
          {/* Focus starts on Cancel, never on the destructive button. */}
          <button autoFocus onClick={onCancel}>
            Cancel
          </button>
          <button className={dryRun ? "primary" : "danger"} disabled={n === 0} onClick={onConfirm}>
            {dryRun ? "Run dry run" : "Delete permanently"}
          </button>
        </div>
      </div>
    </div>
  );
}
