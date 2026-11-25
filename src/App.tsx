import { useEffect, useState } from "react";
import { events } from "./api";
import { Titlebar } from "./components/Titlebar";
import { CleanView } from "./clean/CleanView";
import { ExploreView } from "./explore/ExploreView";

type Tab = "clean" | "explore";

/** Clean (the default) and Explore. Both stay mounted, so switching never loses a scan. */
export function App() {
  const [tab, setTab] = useState<Tab>("clean");

  // "Rescan now" from the tray runs in the Clean tab: show it.
  useEffect(() => {
    const off = events.onRescanRequested(() => setTab("clean"));
    return () => void off.then((f) => f());
  }, []);

  const tabButton = (id: Tab, label: string) => (
    <button
      role="tab"
      id={`tab-${id}`}
      aria-selected={tab === id}
      aria-controls={`panel-${id}`}
      className={tab === id ? "active" : ""}
      onClick={() => setTab(id)}
    >
      {label}
    </button>
  );

  return (
    <div className="app">
      <Titlebar />
      <div className="app-tabs" role="tablist" aria-label="Sweep">
        {tabButton("clean", "Clean")}
        {tabButton("explore", "Explore")}
      </div>
      <main className="main" id="panel-clean" role="tabpanel" aria-labelledby="tab-clean" tabIndex={-1} hidden={tab !== "clean"}>
        <CleanView />
      </main>
      <main className="main" id="panel-explore" role="tabpanel" aria-labelledby="tab-explore" tabIndex={-1} hidden={tab !== "explore"}>
        <ExploreView />
      </main>
    </div>
  );
}
