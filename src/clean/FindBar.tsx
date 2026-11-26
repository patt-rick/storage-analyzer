import type { CandidateKind } from "../api";
import { humanSize } from "../format";
import { KIND_LABEL, type KindFilter, type SortBy } from "./find";

interface Props {
  query: string;
  onQuery: (q: string) => void;
  kind: KindFilter;
  onKind: (k: KindFilter) => void;
  /** Kinds in the scan; the chosen one is always offered too. */
  kinds: CandidateKind[];
  tickedOnly: boolean;
  onTickedOnly: (on: boolean) => void;
  sort: SortBy;
  onSort: (s: SortBy) => void;
  onExpandAll: () => void;
  onCollapseAll: () => void;
  /** Ticked items the filters hide (Reclaim still cleans them). */
  hidden: { count: number; bytes: number };
  onShowAll: () => void;
}

const SORTS: [SortBy, string][] = [
  ["size", "Size"],
  ["oldest", "Oldest"],
  ["name", "Name"],
];

export function FindBar(p: Props) {
  const kinds = p.kind !== "all" && !p.kinds.includes(p.kind) ? [...p.kinds, p.kind] : p.kinds;
  return (
    <div className="find-bar">
      <input
        type="search"
        aria-label="Search"
        placeholder="Search projects, folders, paths…"
        value={p.query}
        onChange={(e) => p.onQuery(e.target.value)}
        onKeyDown={(e) => {
          if (e.key !== "Escape") return;
          // The box's own Escape: never closes a menu or dialog (they listen on window).
          e.stopPropagation();
          e.nativeEvent.stopImmediatePropagation();
          p.onQuery("");
        }}
      />
      <span className="chips" role="group" aria-label="Show">
        Show
        <button
          className={`chip${p.kind === "all" ? " active" : ""}`}
          aria-pressed={p.kind === "all"}
          onClick={() => p.onKind("all")}
        >
          All
        </button>
        {kinds.map((k) => (
          <button
            key={k}
            className={`chip${p.kind === k ? " active" : ""}`}
            aria-pressed={p.kind === k}
            onClick={() => p.onKind(k)}
          >
            {KIND_LABEL[k]}
          </button>
        ))}
      </span>
      <label>
        <input type="checkbox" checked={p.tickedOnly} onChange={(e) => p.onTickedOnly(e.target.checked)} /> Ticked only
      </label>
      <span className="chips" role="group" aria-label="Sort by">
        Sort
        {SORTS.map(([s, label]) => (
          <button
            key={s}
            className={`chip${p.sort === s ? " active" : ""}`}
            aria-pressed={p.sort === s}
            onClick={() => p.onSort(s)}
          >
            {label}
          </button>
        ))}
      </span>
      <button onClick={p.onExpandAll}>Expand all</button>
      <button onClick={p.onCollapseAll}>Collapse all</button>
      {p.hidden.count > 0 && (
        <span className="hidden-ticked">
          {p.hidden.count} ticked {p.hidden.count === 1 ? "item" : "items"} ({humanSize(p.hidden.bytes)}) not shown:
          Reclaim still cleans {p.hidden.count === 1 ? "it" : "them"}.{" "}
          <button className="link" onClick={p.onShowAll}>
            Show all
          </button>
        </span>
      )}
    </div>
  );
}
