import { useId, useRef } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import type { Candidate, GitBadge } from "../api";
import type { GroupBy, Row } from "./grouping";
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
}

export function CandidateList({ rows, groupBy, selection, now, onToggle, onToggleGroup, onContextMenu }: Props) {
  const parentRef = useRef<HTMLDivElement>(null);
  const v = useVirtualizer({
    count: rows.length,
    getScrollElement: () => parentRef.current,
    estimateSize: (i) => (rows[i].type === "group" ? 34 : 44),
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
  label: string;
  total: number;
  cands: Candidate[];
  selection: ReadonlySet<string>;
  onToggleGroup: (cands: Candidate[], on: boolean) => void;
}) {
  const eligible = props.cands.filter((c) => c.eligible);
  const all = eligible.length > 0 && eligible.every((c) => props.selection.has(c.id));
  return (
    <div className="group-row">
      <input
        type="checkbox"
        aria-label={`All in ${props.label}`}
        checked={all}
        disabled={eligible.length === 0}
        onChange={() => props.onToggleGroup(props.cands, !all)}
      />
      <span className="item-main">{props.label}</span>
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
}) {
  const { c } = props;
  // A cache or Docker row is named by its label; a project folder by
  // whichever of folder and project the grouping doesn't already show.
  const named = c.kind !== "projectFolder" || props.groupBy === "project";
  const title = named ? c.folder : c.project;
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
      <span className="size">{c.size == null ? "measuring…" : humanSize(c.size)}</span>
    </div>
  );
}
