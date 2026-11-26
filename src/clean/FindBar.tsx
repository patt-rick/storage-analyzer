import type { CandidateKind } from "../api";
import { Icon } from "../components/icons";
import { humanSize } from "../format";
import { KIND_LABEL, type KindFilter, type SortBy } from "./find";
import type { GroupBy } from "./grouping";

interface Props {
  query: string;
  onQuery: (q: string) => void;
  kind: KindFilter;
  onKind: (k: KindFilter) => void;
  /** Kinds in the scan; the chosen one is always offered too. */
  kinds: CandidateKind[];
  tickedOnly: boolean;
  onTickedOnly: (on: boolean) => void;
  groupBy: GroupBy;
  onGroupBy: (g: GroupBy) => void;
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
const GROUPS: [GroupBy, string][] = [
  ["project", "Project"],
  ["kind", "Kind"],
];

export function FindBar(p: Props) {
  const kinds = p.kind !== "all" && !p.kinds.includes(p.kind) ? [...p.kinds, p.kind] : p.kinds;
  return (
    <div className="find">
      <div className="find-bar">
        <label className="search">
          <Icon name="search" size={14} />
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
        </label>
        <span className="chips" role="group" aria-label="Show">
          <button className="chip" aria-pressed={p.kind === "all"} onClick={() => p.onKind("all")}>
            All
          </button>
          {kinds.map((k) => (
            <button key={k} className="chip" aria-pressed={p.kind === k} onClick={() => p.onKind(k)}>
              <span className="dot" style={{ background: `var(--kind-${k})` }} />
              {KIND_LABEL[k]}
            </button>
          ))}
        </span>
        <label className={`chip toggle${p.tickedOnly ? " active" : ""}`}>
          <input type="checkbox" checked={p.tickedOnly} onChange={(e) => p.onTickedOnly(e.target.checked)} /> Ticked
          only
        </label>
        <span className="find-spacer" />
        <span className="seg" role="group" aria-label="Group by">
          {GROUPS.map(([g, label]) => (
            <button key={g} aria-pressed={p.groupBy === g} onClick={() => p.onGroupBy(g)}>
              {label}
            </button>
          ))}
        </span>
        <span className="seg" role="group" aria-label="Sort by">
          {SORTS.map(([s, label]) => (
            <button key={s} aria-pressed={p.sort === s} onClick={() => p.onSort(s)}>
              {label}
            </button>
          ))}
        </span>
        <button className="icon" aria-label="Expand all" title="Expand all" onClick={p.onExpandAll}>
          <Icon name="expand" size={15} />
        </button>
        <button className="icon" aria-label="Collapse all" title="Collapse all" onClick={p.onCollapseAll}>
          <Icon name="collapse" size={15} />
        </button>
      </div>
      {p.hidden.count > 0 && (
        <div className="hidden-ticked">
          {p.hidden.count} ticked {p.hidden.count === 1 ? "item" : "items"} ({humanSize(p.hidden.bytes)}) not shown:
          Reclaim still cleans {p.hidden.count === 1 ? "it" : "them"}.{" "}
          <button className="link" onClick={p.onShowAll}>
            Show all
          </button>
        </div>
      )}
    </div>
  );
}
