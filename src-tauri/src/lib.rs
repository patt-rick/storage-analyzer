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
mod rules;
mod safety;
mod scan;
mod size;
mod sources;
mod store;
mod sweep;
#[cfg(test)]
mod testutil;

use std::sync::Arc;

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
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
