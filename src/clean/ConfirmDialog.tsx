import { useId } from "react";
import { createPortal } from "react-dom";
import type { Candidate } from "../api";
import { humanSize } from "../format";
import { groupCandidates, noun } from "./grouping";
import { useModal } from "./useModal";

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

  const modalRef = useModal(onCancel);

  return createPortal(
    <div className="modal-backdrop" ref={modalRef}>
      <div className="modal" role="dialog" aria-modal="true" aria-labelledby={headingId} tabIndex={-1}>
        <h2 id={headingId}>
          {dryRun ? "Dry run" : "Reclaim"} {humanSize(total)}
          {unmeasured > 0 && ` (${unmeasured} not yet measured)`}
        </h2>
        <p>
          {n} {noun(items)}{" "}
          {dryRun
            ? "will be checked; nothing will be deleted."
            : "will be permanently deleted. They can be rebuilt, but not restored."}
        </p>
        {!dryRun && items.some((c) => c.kind === "cache") && (
          <p>
            Caches are cleaned with their own tool (npm, pnpm, yarn, pip, dotnet) where it is installed; Cargo and
            Gradle caches are deleted.
          </p>
        )}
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
    </div>,
    document.body,
  );
}
