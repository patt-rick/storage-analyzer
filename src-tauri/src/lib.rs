mod categories;
mod clean;
mod git;
mod commands;
mod defaults;
mod delete;
mod drives;
mod exclude;
mod model;
mod platform;
mod proc;
#[cfg(test)]
mod testutil;
mod queries;
mod rules;
mod safety;
mod scan;
mod size;
mod store;
mod sweep;
mod sources;

use commands::SharedScan;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(SharedScan::default())
        .invoke_handler(tauri::generate_handler![
            commands::scan,
            commands::get_children,
            commands::get_treemap,
            commands::get_largest_files,
            commands::get_type_breakdown,
            commands::list_drives,
            commands::open_in_explorer,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
