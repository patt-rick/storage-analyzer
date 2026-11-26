import { useId } from "react";
import { Icon, type IconName } from "./icons";
import { Logo } from "./Logo";

export type Page = "clean" | "explore" | "history" | "settings";

const MAIN: [Page, string, IconName][] = [
  ["clean", "Clean", "broom"],
  ["explore", "Explore", "grid"],
  ["history", "History", "clock"],
];

export interface SidebarHints {
  /** Reclaimable size, shown by Clean. */
  clean?: string;
  /** Explore is scanning. */
  exploreBusy?: boolean;
  /** "… freed", shown by History. */
  history?: string;
  /** Settings has unsaved edits. */
  settings?: string;
}

export function Sidebar({
  page,
  onPage,
  hints,
  footer,
}: {
  page: Page;
  onPage: (p: Page) => void;
  hints: SidebarHints;
  /** Shown above Settings (the update banner). */
  footer?: React.ReactNode;
}) {
  const idBase = useId();
  const item = (id: Page, label: string, icon: IconName, hint?: React.ReactNode) => (
    <button
      key={id}
      className="nav-item"
      aria-current={page === id ? "page" : undefined}
      aria-label={label}
      aria-describedby={hint ? `${idBase}-${id}` : undefined}
      title={label}
      onClick={() => onPage(id)}
    >
      <Icon name={icon} />
      <span className="nav-label">{label}</span>
      {hint && (
        // Named by the label; the hint is its description (read after it).
        <span className="nav-hint" id={`${idBase}-${id}`}>
          {hint}
        </span>
      )}
    </button>
  );
  const hintFor = (id: Page): React.ReactNode => {
    if (id === "clean") return hints.clean;
    if (id === "history") return hints.history;
    if (id === "settings") return hints.settings && <span className="unsaved">{hints.settings}</span>;
    return hints.exploreBusy ? (
      <>
        <span className="spinner" aria-hidden="true" />
        <span className="sr-only">Scanning</span>
      </>
    ) : undefined;
  };
  return (
    <nav className="sidebar" aria-label="Sweep">
      <div className="wordmark">
        <Logo size={34} />
        <span className="wordmark-text">sweep</span>
      </div>
      {MAIN.map(([id, label, icon]) => item(id, label, icon, hintFor(id)))}
      <div className="nav-spacer" />
      {footer}
      {item("settings", "Settings", "gear", hintFor("settings"))}
    </nav>
  );
}
