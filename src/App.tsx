import { Titlebar } from "./components/Titlebar";
import { CleanView } from "./clean/CleanView";

// The Explore tab returns in build step 7.
export function App() {
  return (
    <div className="app">
      <Titlebar />
      <main className="main" tabIndex={-1}>
        <CleanView />
      </main>
    </div>
  );
}
