import { Icon, type IconName } from "./icons";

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
}

export function Sidebar({ page, onPage, hints }: { page: Page; onPage: (p: Page) => void; hints: SidebarHints }) {
  const item = (id: Page, label: string, icon: IconName, hint?: React.ReactNode) => (
    <button
      key={id}
      className="nav-item"
      aria-current={page === id ? "page" : undefined}
      aria-label={label}
      title={label}
      onClick={() => onPage(id)}
    >
      <Icon name={icon} />
      <span className="nav-label">{label}</span>
      {hint && (
        <span className="nav-hint" aria-hidden="true">
          {hint}
        </span>
      )}
    </button>
  );
  const hintFor = (id: Page): React.ReactNode => {
    if (id === "clean") return hints.clean;
    if (id === "history") return hints.history;
    return hints.exploreBusy ? <span className="spinner" /> : undefined;
  };
  return (
    <nav className="sidebar" aria-label="Sweep">
      <div className="wordmark">
        <span className="wordmark-dot" />
        <span className="wordmark-text">sweep</span>
      </div>
      {MAIN.map(([id, label, icon]) => item(id, label, icon, hintFor(id)))}
      <div className="nav-spacer" />
      {item("settings", "Settings", "gear")}
    </nav>
  );
}
