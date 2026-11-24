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
  const total = items.reduce((s, c) => s + (c.size ?? 0), 0);
  const kinds = groupCandidates(items, "kind");
  const n = items.length;
  return (
    <div className="modal-backdrop">
      <div className="modal" role="dialog" aria-label="Confirm reclaim">
        <h2>
          {dryRun ? "Dry run" : "Reclaim"} {humanSize(total)}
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
          <button onClick={onCancel}>Cancel</button>
          <button className={dryRun ? "primary" : "danger"} onClick={onConfirm}>
            {dryRun ? "Run dry run" : "Delete permanently"}
          </button>
        </div>
      </div>
    </div>
  );
}
