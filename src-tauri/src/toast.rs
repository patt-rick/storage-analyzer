//! Toasts. A click on one (while it is on screen) opens Sweep's window
//! (Decision 13). No buttons.

use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

/// Register the click handler. Call in setup, before any toast: the plugin
/// reports clicks only once a handler exists.
pub fn init(app: &AppHandle) {
    let h = app.clone();
    let _ = app.notification().on_action(move |_| crate::window::open(&h));
}

pub fn show(app: &AppHandle, title: &str, body: &str) {
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        eprintln!("Sweep: toast: {e}");
    }
}
