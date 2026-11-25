//! The daily background rescan and its reminder (spec: Background).
//! A background scan only scans (Decision 1): it never cleans, and nothing
//! it does can delete. The rules live in `reminder.rs`; this file applies
//! them.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use crate::clean_cmds::{start_scan, AppState, ScanEnd, ScanOrigin};
use crate::model::now_secs;
use crate::reminder::{self, Step, CHECK_SECS, FIRST_CHECK_SECS, RETRY_SECS};
use crate::{toast, tray, window};

/// Start the scheduler thread: first check soon after start, then hourly.
pub fn start(app: AppHandle) {
    let _ = std::thread::Builder::new().name("sweep-schedule".into()).spawn(move || {
        let mut wait = FIRST_CHECK_SECS;
        loop {
            std::thread::sleep(Duration::from_secs(wait.max(60) as u64));
            wait = tick(&app);
        }
    });
}

/// One check; returns how many seconds until the next.
fn tick(app: &AppHandle) -> i64 {
    let st = app.state::<Arc<AppState>>().inner().clone();
    let now = now_secs();
    let Ok(s) = st.schedule_state() else { return RETRY_SECS };
    // An expired 24-hour pause shows as resumed (Decision 8).
    tray::show_pause(app, s.paused(now));
    match reminder::next_step(now, s.last_scan_at, window::is_open(app), !st.is_idle()) {
        Step::Wait(secs) => secs,
        // Refused (a scan or clean started meanwhile, settings unreadable):
        // tried again soon.
        Step::Scan => match start_scan(app.clone(), st, new_scan_id("daily"), ScanOrigin::Daily, scan_ended) {
            Ok(()) => CHECK_SECS,
            Err(_) => RETRY_SECS,
        },
    }
}

fn new_scan_id(origin: &str) -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{origin}-{nanos}-{}", N.fetch_add(1, Ordering::Relaxed))
}

/// After any scan that ran to the end: the tooltip shows the new total; a daily scan may remind;
/// a scan the user asked for (tray, or the page's Rescan once the window is
/// gone) reports its result (Decisions 9, 10). `notify` never toasts while
/// the window is open.
pub fn scan_ended(app: &AppHandle, st: &Arc<AppState>, end: ScanEnd) {
    // A cancelled scan's partial rows would understate the total.
    if end.cancelled {
        return;
    }
    tray::refresh_total(app);
    match end.origin {
        ScanOrigin::Daily => notify(app, st, false),
        ScanOrigin::User | ScanOrigin::Tray => notify(app, st, true),
    }
}

/// `asked`: the user chose Rescan now, so the result is shown whatever the
/// total. Never while the window is open: the page shows it.
fn notify(app: &AppHandle, st: &Arc<AppState>, asked: bool) {
    if window::is_open(app) {
        return;
    }
    let (Ok(settings), Ok(Some(total))) = (st.settings(), st.pre_ticked_total()) else { return };
    let now = now_secs();
    let threshold = reminder::threshold_bytes(settings.reminder_gb);
    let mut due = false;
    let saved = st.update_schedule(|s| {
        if let Some(next) = reminder::remind(s, total, threshold, now) {
            *s = next;
            due = true;
        }
    });
    // A reminder that couldn't be recorded isn't shown: it would repeat.
    if asked || (due && saved.is_ok()) {
        toast::show(app, &reminder::toast_title(total), "Click to review what Sweep can reclaim.");
    }
}

/// "Rescan now" in the tray (Decision 9).
pub fn rescan_now(app: &AppHandle) {
    if window::is_open(app) {
        window::open(app);
        let _ = app.emit_to(window::MAIN, "rescan-requested", ());
        return;
    }
    let st = app.state::<Arc<AppState>>().inner().clone();
    if let Err(e) = start_scan(app.clone(), st, new_scan_id("tray"), ScanOrigin::Tray, scan_ended) {
        toast::show(app, "Sweep", &e);
    }
}

#[cfg(test)]
mod tests {
    /// The text of `start_scan`, from its signature to its closing brace.
    fn start_scan_body() -> &'static str {
        let src = include_str!("clean_cmds.rs");
        let from = src.find("pub fn start_scan(").expect("start_scan exists");
        // Its closing brace is the first `}` at the start of a line (CRLF or LF).
        let len = src[from..].find("\n}").expect("start_scan ends");
        &src[from..from + len + 2]
    }

    /// Decision 1, made structural: the background modules, and the one
    /// function of `clean_cmds.rs` a daily scan runs, never name anything
    /// that cleans or deletes. A daily scan reaches only `start_scan`
    /// (scan, save, record).
    #[test]
    fn background_modules_never_reach_a_clean_or_a_delete() {
        let modules = [
            ("schedule.rs", include_str!("schedule.rs")),
            ("reminder.rs", include_str!("reminder.rs")),
            ("tray.rs", include_str!("tray.rs")),
            ("toast.rs", include_str!("toast.rs")),
            ("window.rs", include_str!("window.rs")),
            ("background.rs", include_str!("background.rs")),
            ("autostart.rs", include_str!("autostart.rs")),
            // The one function of clean_cmds.rs the background path runs.
            ("clean_cmds.rs: start_scan", start_scan_body()),
        ];
        let banned = [
            "clean::",
            "run_clean",
            "clean_cmds::clean",
            "delete::",
            "remove_dir",
            "remove_file",
            "claim_clean",
            ".clean(",
        ];
        for (name, src) in modules {
            let code = src.split("#[cfg(test)]").next().unwrap_or_default();
            assert!(!code.trim().is_empty(), "{name}: nothing to check");
            for b in banned {
                assert!(!code.contains(b), "{name} names `{b}`: background code must never clean or delete");
            }
        }
    }
}
