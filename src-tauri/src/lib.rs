mod autostart;
mod background;
mod categories;
mod clean;
mod clean_cmds;
mod commands;
mod defaults;
mod delete;
mod drives;
mod exclude;
mod git;
mod model;
mod platform;
mod proc;
mod queries;
mod reminder;
mod rules;
mod running;
mod safety;
mod scan;
mod size;
mod sources;
mod store;
mod sweep;
#[cfg(test)]
mod testutil;

use std::sync::Arc;

use tauri::{Emitter, Manager};

use clean_cmds::AppState;
use commands::SharedScan;
use store::Store;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(SharedScan::default())
        .manage(Arc::new(AppState::new({
            let store = Store::new(Store::default_dir());
            store.remove_stale_temp_files();
            store
        })))
        // Closing mid-clean would stop deletes half-way: refuse and tell the UI.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.state::<Arc<AppState>>().blocks_close() {
                    api.prevent_close();
                    let _ = window.emit("close-blocked", ());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            // Explore (UI hidden until build step 7)
            commands::scan,
            commands::get_children,
            commands::get_treemap,
            commands::get_largest_files,
            commands::get_type_breakdown,
            commands::list_drives,
            commands::open_in_explorer,
            // Clean
            clean_cmds::get_settings,
            clean_cmds::set_settings,
            clean_cmds::get_results,
            clean_cmds::scan_start,
            clean_cmds::scan_cancel,
            clean_cmds::clean,
            clean_cmds::clean_cancel,
            clean_cmds::scan_status,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
