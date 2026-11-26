import { useCallback, useEffect, useState } from "react";
import { events } from "./api";
import { Titlebar } from "./components/Titlebar";
import { Sidebar, type Page } from "./components/Sidebar";
import { CleanView, type CleanStatus } from "./clean/CleanView";
import { ExploreView } from "./explore/ExploreView";
import { HistoryPage } from "./history/HistoryPage";
import { SettingsPage } from "./settings/SettingsPage";
import { humanSize } from "./format";
import { UpdateBanner } from "./update/UpdateBanner";
import { useUpdater } from "./update/useUpdater";

/**
 * The shell: a sidebar and four pages. Every page stays mounted, so switching
 * never loses a scan or unsaved settings. Clean's <main> comes first (the
 * dialogs' focus fallback looks for the first one).
 */
export function App() {
  const [page, setPage] = useState<Page>("clean");
  const [clean, setClean] = useState<CleanStatus>({ reclaimable: 0, busy: false });
  const [settingsRev, setSettingsRev] = useState(0);
  const [cleanRev, setCleanRev] = useState(0);
  const [exploreBusy, setExploreBusy] = useState(false);
  const [freed, setFreed] = useState(0);
  const [settingsDirty, setSettingsDirty] = useState(false);
  const updater = useUpdater();

  // "Rescan now" from the tray runs on the Clean page: show it.
  useEffect(() => {
    const off = events.onRescanRequested(() => setPage("clean"));
    return () => void off.then((f) => f());
  }, []);

  const onCleaned = useCallback(() => setCleanRev((r) => r + 1), []);
  const onSaved = useCallback(() => setSettingsRev((r) => r + 1), []);

  const panel = (id: Page, label: string, children: React.ReactNode) => (
    <main className="main" id={`page-${id}`} aria-label={label} tabIndex={-1} hidden={page !== id}>
      {children}
    </main>
  );

  return (
    <div className="app">
      <Titlebar />
      <div className="shell">
        <Sidebar
          page={page}
          onPage={setPage}
          footer={<UpdateBanner updater={updater} busy={clean.busy} />}
          hints={{
            clean: clean.reclaimable > 0 ? humanSize(clean.reclaimable) : undefined,
            exploreBusy,
            history: freed > 0 ? `${humanSize(freed)} freed` : undefined,
            settings: settingsDirty ? "Unsaved" : undefined,
          }}
        />
        <div className="pages">
          {panel(
            "clean",
            "Clean",
            <CleanView
              settingsRev={settingsRev}
              settingsDirty={settingsDirty}
              onStatus={setClean}
              onCleaned={onCleaned}
            />,
          )}
          {panel("explore", "Explore", <ExploreView onScanning={setExploreBusy} />)}
          {panel("history", "History", <HistoryPage active={page === "history"} rev={cleanRev} onFreed={setFreed} />)}
          {panel(
            "settings",
            "Settings",
            <SettingsPage
              active={page === "settings"}
              busy={clean.busy}
              onSaved={onSaved}
              onDirty={setSettingsDirty}
              updater={updater}
            />,
          )}
        </div>
      </div>
    </div>
  );
}
