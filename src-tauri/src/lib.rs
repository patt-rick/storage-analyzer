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
mod schedule;
mod size;
mod sources;
mod store;
mod sweep;
#[cfg(test)]
mod testutil;
mod toast;
mod tray;
mod update;
mod window;

use std::sync::Arc;

use tauri::Manager;

use clean_cmds::AppState;
use commands::SharedScan;
use store::Store;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        // First plugin (Decision 12): a second start opens this instance's
        // window instead; a second start at sign-in does nothing.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if !autostart::launched_in_background(&argv) {
                window::open(app);
            }
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(SharedScan::default())
        .manage(update::Found::default())
        .manage(Arc::new(AppState::new({
            let store = Store::new(Store::default_dir());
            store.remove_stale_temp_files();
            store
        })))
        // The window closed: drop the held Explore scan (it can be hundreds
        // of MB) so the tray process stays small. Dropped off the event loop.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                if window.label() == window::MAIN {
                    let tree = window.state::<SharedScan>().lock().unwrap_or_else(|e| e.into_inner()).clear();
                    std::thread::spawn(move || drop(tree));
                }
            }
        })
        .setup(|app| {
            toast::init(app.handle());
            tray::build(app)?;
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let st = handle.state::<Arc<AppState>>().inner().clone();
                // Unreadable settings: leave the Run value as it is.
                if let Ok(s) = st.settings() {
                    if let Err(e) = autostart::apply(s.autostart) {
                        eprintln!("Sweep: start with Windows: {e}");
                    }
                }
                if let Ok(s) = st.schedule_state() {
                    tray::show_pause(&handle, s.paused(model::now_secs()));
                    tray::show_total(&handle, s.last_total);
                }
                schedule::start(handle.clone());
                update::start(handle.clone());
            });
            // A start at sign-in (`--background`) creates no window at all.
            let args = std::env::args_os().map(|a| a.to_string_lossy().into_owned());
            // Just updated: the user pressed Install in the window, so it comes back.
            let updated = app.state::<Arc<AppState>>().store().take_update_marker();
            if updated || !autostart::launched_in_background(args) {
                window::open(app.handle());
            }
            Ok(())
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
            clean_cmds::get_history,
            update::update_status,
            update::update_check,
            update::update_install,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");
    app.run(|app, event| {
        if let tauri::RunEvent::ExitRequested { code, api, .. } = event {
            if !app.state::<Arc<AppState>>().exit_allowed(code) {
                api.prevent_exit();
            }
        }
    });
}
