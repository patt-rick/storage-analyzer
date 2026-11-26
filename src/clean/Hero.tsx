import type { ReactNode } from "react";
import { humanSize } from "../format";

/** The top of the Clean page: what can be reclaimed, what's ticked, the actions. */
export function Hero(props: {
  reclaimable: number;
  selected: number;
  /** Items ticked. */
  ticked: number;
  count: number;
  /** "folders" or "items" for `count`. */
  noun: string;
  /** Dry run / Recycle Bin mode, said under the figure. */
  mode: string | null;
  /** Settings has unsaved edits (e.g. Dry run turned on but not saved). */
  unsaved?: boolean;
  children?: ReactNode;
}) {
  return (
    <div className="hero">
      <div className="hero-figure">
        <div className="muted">You can reclaim</div>
        <strong className="hero-num" data-testid="reclaimable">
          {humanSize(props.reclaimable)}
        </strong>
        <div className="muted">
          <span data-testid="selected">{humanSize(props.selected)}</span> ticked · {props.ticked} of {props.count}{" "}
          {props.noun}
          {props.mode && <span className="hero-mode"> · {props.mode}</span>}
          {props.unsaved && <span className="hero-mode"> · Settings has unsaved changes: they don't apply yet</span>}
        </div>
      </div>
      <div className="hero-actions">{props.children}</div>
    </div>
  );
}
