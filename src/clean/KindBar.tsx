import type { Candidate, CandidateKind } from "../api";
import { humanSize } from "../format";
import { KIND_LABEL, kindsPresent } from "./find";

/** Reclaimable bytes per kind (eligible items, as the hero's figure counts them). */
export function kindTotals(cands: Candidate[]): { kind: CandidateKind; bytes: number }[] {
  return kindsPresent(cands)
    .map((kind) => ({
      kind,
      bytes: cands.reduce((s, c) => (c.kind === kind && c.eligible ? s + (c.size ?? 0) : s), 0),
    }))
    .filter((k) => k.bytes > 0);
}

/** One bar split by kind, with a legend. Nothing while nothing can be reclaimed. */
export function KindBar({ cands }: { cands: Candidate[] }) {
  const kinds = kindTotals(cands);
  const total = kinds.reduce((s, k) => s + k.bytes, 0);
  if (total === 0) return null;
  const label = kinds.map((k) => `${KIND_LABEL[k.kind]} ${humanSize(k.bytes)}`).join(", ");
  return (
    <div className="kindbar">
      <div className="kindbar-bar" role="img" aria-label={`Reclaimable by kind: ${label}`}>
        {kinds.map((k) => (
          <i key={k.kind} style={{ flexGrow: k.bytes, background: `var(--kind-${k.kind})` }} />
        ))}
      </div>
      <div className="kindbar-legend" aria-hidden="true">
        {kinds.map((k) => (
          <span key={k.kind}>
            <span className="dot" style={{ background: `var(--kind-${k.kind})` }} />
            {KIND_LABEL[k.kind]} {humanSize(k.bytes)}
          </span>
        ))}
      </div>
    </div>
  );
}
