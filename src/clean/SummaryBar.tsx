import type { ReactNode } from "react";
import { humanSize } from "../format";

export function SummaryBar(props: {
  reclaimable: number;
  selected: number;
  count: number;
  /** "folders" or "items" for `count` (default "folders"). */
  noun?: string;
  children?: ReactNode;
}) {
  return (
    <div className="summary">
      <div className="summary-figure">
        <strong data-testid="reclaimable">{humanSize(props.reclaimable)}</strong>
        <span>
          reclaimable in {props.count} {props.noun ?? "folders"}
        </span>
      </div>
      <div className="summary-figure">
        <strong data-testid="selected">{humanSize(props.selected)}</strong>
        <span>selected</span>
      </div>
      <div className="summary-spacer" />
      {props.children}
    </div>
  );
}
