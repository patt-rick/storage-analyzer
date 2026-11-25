//! The one main window (Decision 15). Closing it destroys it and its
//! WebView2 processes; Sweep stays in the tray. Opening builds it again from
//! `tauri.conf.json`, and the page loads the saved results at once.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Manager, WebviewWindowBuilder};

pub const MAIN: &str = "main";

/// A build is under way: a second open must not build a second window.
static BUILDING: AtomicBool = AtomicBool::new(false);

/// Open, or being built: either way the user is about to look at it, so no
/// daily scan starts and the tray's Rescan goes to the page.
pub fn is_open(app: &AppHandle) -> bool {
    BUILDING.load(Ordering::SeqCst) || app.get_webview_window(MAIN).is_some()
}

/// Clears `BUILDING` when the build thread ends, panic or not: a stuck flag
/// would keep the window from ever opening again.
struct BuildingOnDrop;
impl Drop for BuildingOnDrop {
    fn drop(&mut self) {
        BUILDING.store(false, Ordering::SeqCst);
    }
}

/// Show the window, building it if it was closed. Safe from any thread:
/// the build runs on a thread of its own (on Windows a window built inside
/// an event handler or a synchronous command deadlocks).
pub fn open(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    if BUILDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let building = BuildingOnDrop;
        // Built by an open that finished just before this one claimed
        // `BUILDING`: show that one instead of building a second.
        if let Some(w) = app.get_webview_window(MAIN) {
            drop(building);
            let _ = w.set_focus();
            return;
        }
        let built = app
            .config()
            .app
            .windows
            .iter()
            .find(|w| w.label == MAIN)
            .cloned()
            .ok_or_else(|| "no main window in tauri.conf.json".to_string())
            .and_then(|cfg| {
                WebviewWindowBuilder::from_config(&app, &cfg)
                    .and_then(|b| b.build())
                    .map_err(|e| e.to_string())
            });
        drop(building);
        match built {
            Ok(w) => {
                let _ = w.set_focus();
            }
            Err(e) => eprintln!("Sweep: couldn't open the window: {e}"),
        }
    });
}
