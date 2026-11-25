import { getCurrentWindow } from "@tauri-apps/api/window";

export function Titlebar() {
  const w = getCurrentWindow();
  return (
    <div className="titlebar" data-tauri-drag-region data-modal-exempt>
      <span className="titlebar-name" data-tauri-drag-region>
        Sweep
      </span>
      <div className="titlebar-controls">
        <button aria-label="Minimize" onClick={() => void w.minimize()}>
          &#x2013;
        </button>
        <button aria-label="Maximize" onClick={() => void w.toggleMaximize()}>
          &#x25A1;
        </button>
        <button
          aria-label="Close"
          title="Close (Sweep keeps running in the tray)"
          className="titlebar-close"
          onClick={() => void w.close()}
        >
          &#x2715;
        </button>
      </div>
    </div>
  );
}
