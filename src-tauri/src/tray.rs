//! Tray icon and menu (spec: Background): Open, Rescan now, Pause
//! reminders (24 h / until resumed), Resume, Quit. A left click opens the window. The tooltip
//! shows the pre-ticked total of the latest results.

use std::sync::Arc;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::clean_cmds::AppState;
use crate::model::now_secs;
use crate::reminder::{self, DAY, UNTIL_RESUMED};

pub const ID: &str = "main";

/// The items whose enabled state follows the pause (Decision 8).
pub struct PauseItems {
    day: MenuItem<Wry>,
    forever: MenuItem<Wry>,
    resume: MenuItem<Wry>,
}

pub fn build(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Sweep", true, None::<&str>)?;
    let rescan = MenuItem::with_id(app, "rescan", "Rescan now", true, None::<&str>)?;
    let day = MenuItem::with_id(app, "pause-day", "Pause reminders for 24 hours", true, None::<&str>)?;
    let forever = MenuItem::with_id(app, "pause-forever", "Pause reminders until I resume", true, None::<&str>)?;
    let resume = MenuItem::with_id(app, "resume", "Resume reminders", false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Sweep", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &rescan,
            &PredefinedMenuItem::separator(app)?,
            &day,
            &forever,
            &resume,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    let mut tray = TrayIconBuilder::with_id(ID)
        .tooltip("Sweep")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| on_menu(app, e.id.as_ref()))
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                crate::window::open(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    app.manage(PauseItems { day, forever, resume });
    Ok(())
}

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        "open" => crate::window::open(app),
        "rescan" => crate::schedule::rescan_now(app),
        "pause-day" => set_pause(app, Some(now_secs() + DAY)),
        "pause-forever" => set_pause(app, Some(UNTIL_RESUMED)),
        "resume" => set_pause(app, None),
        "quit" => quit(app),
        _ => {}
    }
}

/// Saved off the event-loop thread (the save syncs to disk).
fn set_pause(app: &AppHandle, until: Option<i64>) {
    let app = app.clone();
    std::thread::spawn(move || {
        let st = app.state::<Arc<AppState>>().inner().clone();
        match st.update_schedule(|s| s.paused_until = until) {
            Ok(s) => show_pause(&app, s.paused(now_secs())),
            Err(e) => crate::toast::show(&app, "Sweep", &format!("Couldn't change reminders: {e}")),
        }
    });
}

/// Enable the items that make sense for `paused`.
pub fn show_pause(app: &AppHandle, paused: bool) {
    if let Some(p) = app.try_state::<PauseItems>() {
        let _ = p.day.set_enabled(!paused);
        let _ = p.forever.set_enabled(!paused);
        let _ = p.resume.set_enabled(paused);
    }
}

/// Quit (Decision 6): at once, unless a clean runs; then after it.
fn quit(app: &AppHandle) {
    let st = app.state::<Arc<AppState>>().inner().clone();
    if st.request_quit() {
        app.exit(0);
    } else {
        crate::toast::show(
            app,
            "Sweep will quit soon",
            "It stops after the items being cleaned now, then quits.",
        );
    }
}

/// After a scan or clean (the results are in memory then): recount the
/// pre-ticked total, keep it as `lastTotal` and show it. Off the calling
/// thread: the save syncs to disk.
pub fn refresh_total(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let st = app.state::<Arc<AppState>>().inner().clone();
        let total = st.pre_ticked_total().ok().flatten();
        let _ = st.update_schedule(|s| s.last_total = total);
        show_total(&app, total);
    });
}

/// Put `total` in the tooltip (at start: `lastTotal`, no results loaded).
pub fn show_total(app: &AppHandle, total: Option<u64>) {
    if let Some(t) = app.tray_by_id(ID) {
        let _ = t.set_tooltip(Some(reminder::tooltip(total)));
    }
}
