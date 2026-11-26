import { useCallback, useId, useMemo, useRef } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import type { Candidate, GitBadge } from "../api";
import { rowTitle, type GroupBy, type Row } from "./grouping";
import { Icon } from "../components/icons";
import { humanSize, timeAgo } from "../format";

const BADGE: Record<GitBadge, string> = {
  clean: "git clean",
  dirty: "uncommitted changes",
  noGit: "no git",
  unknown: "git unknown",
  notApplicable: "",
};

interface Props {
  rows: Row[];
  groupBy: GroupBy;
  selection: ReadonlySet<string>;
  now: number;
  onToggle: (c: Candidate) => void;
  onToggleGroup: (cands: Candidate[], on: boolean) => void;
  onContextMenu: (c: Candidate, x: number, y: number) => void;
  /** Group keys whose items are hidden; without it every group is open. */
  collapsed?: ReadonlySet<string>;
  onToggleOpen?: (key: string) => void;
  /** A filter is on: the group checkbox ticks only the items shown. */
  filtered?: boolean;
}

export function CandidateList({
  rows,
  groupBy,
  selection,
  now,
  onToggle,
  onToggleGroup,
  onContextMenu,
  collapsed,
  onToggleOpen,
  filtered = false,
}: Props) {
  const parentRef = useRef<HTMLDivElement>(null);
  // Size bars are relative to the largest item in the list.
  const maxSize = useMemo(
    () => rows.reduce((m, r) => (r.type === "item" ? Math.max(m, r.candidate.size ?? 0) : m), 0),
    [rows],
  );
  // Stable keys, so collapsing a group never hands a row another's DOM.
  // Prefixed: a project-view group key can equal a candidate id.
  const getItemKey = useCallback(
    (i: number) => {
      const r = rows[i];
      return r.type === "group" ? `g:${r.group.key}` : `i:${r.candidate.id}`;
    },
    [rows],
  );
  const v = useVirtualizer({
    count: rows.length,
    getItemKey,
    getScrollElement: () => parentRef.current,
    estimateSize: (i) => (rows[i].type === "group" ? 40 : 46),
    overscan: 8,
  });

  return (
    <div ref={parentRef} className="list">
      <div style={{ height: v.getTotalSize(), position: "relative" }}>
        {v.getVirtualItems().map((item) => {
          const row = rows[item.index];
          return (
            <div
              key={item.key}
              data-row
              style={{
                position: "absolute",
                top: 0,
                left: 0,
                width: "100%",
                height: item.size,
                transform: `translateY(${item.start}px)`,
              }}
            >
              {row.type === "group" ? (
                <GroupRow
                  open={!collapsed?.has(row.group.key)}
                  onToggleOpen={onToggleOpen && (() => onToggleOpen(row.group.key))}
                  filtered={filtered}
                  label={row.group.label}
                  total={row.group.total}
                  cands={row.group.candidates}
                  selection={selection}
                  onToggleGroup={onToggleGroup}
                />
              ) : (
                <ItemRow
                  c={row.candidate}
                  groupBy={groupBy}
                  checked={selection.has(row.candidate.id)}
                  now={now}
                  onToggle={onToggle}
                  onContextMenu={onContextMenu}
                  maxSize={maxSize}
                />
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}

function GroupRow(props: {
  open: boolean;
  onToggleOpen?: () => void;
  filtered: boolean;
  label: string;
  total: number;
  cands: Candidate[];
  selection: ReadonlySet<string>;
  onToggleGroup: (cands: Candidate[], on: boolean) => void;
}) {
  const eligible = props.cands.filter((c) => c.eligible);
  const all = eligible.length > 0 && eligible.every((c) => props.selection.has(c.id));
  const ticked = eligible.filter((c) => props.selection.has(c.id));
  const tickedBytes = ticked.reduce((s, c) => s + (c.size ?? 0), 0);
  const n = props.cands.length;
  return (
    <div className="group-row">
      <input
        type="checkbox"
        aria-label={`${props.filtered ? "All shown in" : "All in"} ${props.label}`}
        checked={all}
        disabled={eligible.length === 0}
        onChange={() => props.onToggleGroup(props.cands, !all)}
      />
      {props.onToggleOpen ? (
        <button className="disclosure" aria-expanded={props.open} onClick={props.onToggleOpen}>
          <span aria-hidden="true" className={`chev${props.open ? " open" : ""}`}>
            <Icon name="chevron" size={14} />
          </span>
          <span className="group-label" title={props.label}>
            {props.label}
          </span>
        </button>
      ) : (
        <span className="item-main">{props.label}</span>
      )}
      <span className="group-meta">
        {n} {n === 1 ? "item" : "items"}
        {ticked.length > 0 && ` · ${ticked.length} ticked (${humanSize(tickedBytes)})`}
      </span>
      <span className="size">{humanSize(props.total)}</span>
    </div>
  );
}

function ItemRow(props: {
  c: Candidate;
  groupBy: GroupBy;
  checked: boolean;
  now: number;
  onToggle: (c: Candidate) => void;
  onContextMenu: (c: Candidate, x: number, y: number) => void;
  maxSize: number;
}) {
  const { c } = props;
  const named = c.kind !== "projectFolder" || props.groupBy === "project";
  const title = rowTitle(c, props.groupBy);
  const subId = useId();
  // Eligible rows show why they are (not) ticked and any note; ineligible rows lead with the reason.
  const parts = c.eligible ? [c.tickReason, c.note] : [c.reason, c.note];
  const sub = parts.filter(Boolean).join(" · ") || (named ? c.path : c.folder);
  return (
    <div
      className={`item-row${c.eligible ? "" : " ineligible"}`}
      onContextMenu={(e) => {
        e.preventDefault();
        props.onContextMenu(c, e.clientX, e.clientY);
      }}
    >
      <input
        type="checkbox"
        aria-label={title}
        aria-describedby={subId}
        title={c.path}
        checked={props.checked}
        disabled={!c.eligible}
        onChange={() => props.onToggle(c)}
      />
      <div className="item-main">
        <span>{title}</span>
        <span className="sub" id={subId}>
          {sub}
        </span>
      </div>
      <span className="age">{c.lastTouched == null ? "" : timeAgo(c.lastTouched, props.now)}</span>
      <span className={`badge ${c.badge}`}>{BADGE[c.badge]}</span>
      <span className="size">
        {c.size == null ? "measuring…" : humanSize(c.size)}
        <i
          className={`size-bar kind-${c.kind}`}
          aria-hidden="true"
          style={{ width: `${props.maxSize > 0 ? Math.max(2, ((c.size ?? 0) / props.maxSize) * 100) : 0}%` }}
        />
      </span>
    </div>
  );
}
