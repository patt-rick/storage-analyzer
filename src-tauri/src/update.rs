//! Updates (1.1): Sweep looks for a newer signed release on GitHub, says so
//! (sidebar, and once per version a toast while the window is closed), and
//! installs it only when the user presses Install and nothing is running.
//! The installer ends this process, so installing claims the busy state:
//! no scan or clean can start meanwhile and be cut off half-way.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::UpdaterExt;

use crate::clean_cmds::AppState;

/// First look, after start-up has settled.
const FIRST_CHECK: Duration = Duration::from_secs(30);
/// How often the thread wakes to see whether a look is due (sleep doesn't
/// count while the PC sleeps, so the day is measured on the wall clock).
const WAKE: Duration = Duration::from_secs(3600);
/// A successful look counts for a day.
const EVERY_SECS: i64 = 24 * 3600;

/// Is a look due? `last`: the last successful one (wall-clock seconds).
fn due(now: i64, last: Option<i64>, wanted: bool) -> bool {
    wanted && last.is_none_or(|l| now - l >= EVERY_SECS || now < l)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub notes: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    /// This Sweep's version.
    current: String,
    /// A newer version found by the last check, if any.
    available: Option<UpdateInfo>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    downloaded: u64,
    total: Option<u64>,
}

/// What the last check found, and the last version a toast was shown for.
#[derive(Default)]
pub struct Found {
    available: Mutex<Option<UpdateInfo>>,
    toasted: Mutex<Option<String>>,
}

impl Found {
    fn set(&self, info: Option<UpdateInfo>) {
        *self.available.lock().unwrap_or_else(|e| e.into_inner()) = info;
    }
    fn get(&self) -> Option<UpdateInfo> {
        self.available.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// A toast for `version`, unless one was already shown for it.
    fn should_toast(&self, version: &str, window_open: bool) -> bool {
        if window_open {
            return false;
        }
        let mut t = self.toasted.lock().unwrap_or_else(|e| e.into_inner());
        if t.as_deref() == Some(version) {
            return false;
        }
        *t = Some(version.to_string());
        true
    }
}

async fn check(app: &AppHandle) -> Result<Option<UpdateInfo>, String> {
    let found = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?
        .map(|u| UpdateInfo { version: u.version.clone(), notes: u.body.clone() });
    app.state::<Found>().set(found.clone());
    // `null` too: a banner for a release that was pulled goes away.
    let _ = app.emit("update-available", found.clone());
    Ok(found)
}

/// The daily look, in the background (the window may be closed). Quiet on
/// failure (offline): the next look tries again.
pub fn start(app: AppHandle) {
    let _ = std::thread::Builder::new().name("sweep-update".into()).spawn(move || {
        std::thread::sleep(FIRST_CHECK);
        // Only the network: a scan or clean running doesn't hold it up.
        let mut last: Option<i64> = None;
        loop {
            let st = app.state::<Arc<AppState>>().inner().clone();
            let wanted = st.settings().map(|s| s.auto_update).unwrap_or(false);
            let now = crate::model::now_secs();
            if due(now, last, wanted) {
                // A failed look (offline) is tried again at the next wake.
                if let Ok(found) = tauri::async_runtime::block_on(check(&app)) {
                    last = Some(now);
                    if let Some(info) = found {
                        if app.state::<Found>().should_toast(&info.version, crate::window::is_open(&app)) {
                            crate::toast::show(
                                &app,
                                &format!("Sweep {} is available", info.version),
                                "Open Sweep to install it.",
                            );
                        }
                    }
                }
            }
            std::thread::sleep(WAKE);
        }
    });
}

#[tauri::command]
pub fn update_status(app: AppHandle) -> UpdateStatus {
    UpdateStatus {
        current: app.package_info().version.to_string(),
        available: app.state::<Found>().get(),
    }
}

/// "Check for updates" in Settings: the answer, or why it failed.
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<Option<UpdateInfo>, String> {
    check(&app).await
}

/// Download, verify (signature) and run the installer, which ends Sweep and
/// starts the new version. Refused while a scan or clean runs.
#[tauri::command]
pub async fn update_install(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let st = state.inner().clone();
    st.claim_update()?;
    let result = async {
        let update = app
            .updater()
            .map_err(|e| e.to_string())?
            .check()
            .await
            .map_err(|e| e.to_string())?;
        let Some(update) = update else {
            // The release was pulled: drop the banner.
            app.state::<Found>().set(None);
            let _ = app.emit("update-available", None::<UpdateInfo>);
            return Err("Sweep is already up to date".to_string());
        };
        let marker = st.clone();
        let mut downloaded = 0u64;
        let progress = app.clone();
        update
            .download_and_install(
                move |chunk, total| {
                    downloaded += chunk as u64;
                    let _ = progress.emit("update-progress", Progress { downloaded, total });
                },
                // Downloaded and verified; the installer runs next. It restarts
                // Sweep with the arguments it had, so a sign-in start would come
                // back without its window: the marker opens it.
                move || {
                    let _ = marker.store().set_update_marker();
                },
            )
            .await
            .map_err(|e| e.to_string())
    }
    .await;
    // Reached only if installing failed (on Windows a success ends the process).
    if result.is_err() {
        st.store().take_update_marker();
    }
    st.end_update();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_is_due_daily_by_the_wall_clock_and_only_when_wanted() {
        assert!(due(1000, None, true), "first look");
        assert!(!due(1000, None, false), "switched off");
        assert!(!due(1000 + EVERY_SECS - 1, Some(1000), true));
        assert!(due(1000 + EVERY_SECS, Some(1000), true));
        assert!(due(500, Some(1000), true), "clock moved back: look again");
    }

    #[test]
    fn a_toast_once_per_version_and_only_while_the_window_is_closed() {
        let f = Found::default();
        assert!(!f.should_toast("1.1.1", true), "window open: the sidebar says it");
        assert!(f.should_toast("1.1.1", false));
        assert!(!f.should_toast("1.1.1", false), "not again for the same version");
        assert!(f.should_toast("1.1.2", false));
    }
}
