//! Start with Windows (Decision 11): Sweep's value under HKCU\…\Run, kept
//! in step with Settings → autostart. A start at sign-in passes
//! `--background` and opens no window.

use std::path::Path;

use crate::platform;

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Same name the Tauri NSIS uninstaller removes (`${PRODUCTNAME}`).
pub const RUN_VALUE: &str = "Sweep";
pub const BACKGROUND_ARG: &str = "--background";

/// The Run value's data: start in the tray, without a window.
pub fn run_command(exe: &Path) -> String {
    format!("\"{}\" {BACKGROUND_ARG}", exe.display())
}

/// Was this process started by the Run value? `args[0]` is the exe.
pub fn launched_in_background<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().skip(1).any(|a| a.as_ref() == BACKGROUND_ARG)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Keep,
    Set(String),
    Delete,
}

/// What to do to the Run value, now `current`, so autostart is `want`.
pub fn change(current: Option<&str>, want: bool, command: &str) -> Change {
    match (want, current) {
        (true, Some(c)) if c == command => Change::Keep,
        (true, _) => Change::Set(command.to_string()),
        (false, Some(_)) => Change::Delete,
        (false, None) => Change::Keep,
    }
}

/// Debug builds, and any exe under a `target` folder (`…\target\debug`,
/// `…\target\<triple>\release`, …), leave the Run key alone unless `SWEEP_DEV_AUTOSTART=1`: a sign-in
/// must never start a build out of the repo (Decision 11).
pub fn may_touch_registry(debug_build: bool, exe: &Path, dev_opt_in: Option<&str>) -> bool {
    if dev_opt_in == Some("1") {
        return true;
    }
    let in_repo = exe
        .parent()
        .is_some_and(|d| d.components().any(|c| c.as_os_str().eq_ignore_ascii_case("target")));
    !debug_build && !in_repo
}

/// Make the Run value match `want` for this exe.
pub fn apply(want: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let opt_in = std::env::var("SWEEP_DEV_AUTOSTART").ok();
    if !may_touch_registry(cfg!(debug_assertions), &exe, opt_in.as_deref()) {
        return Ok(());
    }
    apply_at(RUN_KEY, want, &run_command(&exe))
}

fn apply_at(key: &str, want: bool, command: &str) -> Result<(), String> {
    let current = platform::user_reg_get(key, RUN_VALUE).map_err(|e| e.to_string())?;
    match change(current.as_deref(), want, command) {
        Change::Keep => Ok(()),
        Change::Set(c) => platform::user_reg_set(key, RUN_VALUE, &c),
        Change::Delete => platform::user_reg_delete(key, RUN_VALUE),
    }
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_run_command_quotes_the_exe_and_asks_for_the_tray() {
        assert_eq!(
            run_command(Path::new(r"C:\Program Files\Sweep\Sweep.exe")),
            r#""C:\Program Files\Sweep\Sweep.exe" --background"#
        );
    }

    #[test]
    fn background_launch_is_read_from_the_arguments_after_the_exe() {
        assert!(launched_in_background(["sweep.exe", "--background"]));
        assert!(!launched_in_background(["sweep.exe"]));
        assert!(!launched_in_background(["--background"]), "argv[0] is the exe, not a flag");
        assert!(!launched_in_background(["sweep.exe", "--background=no"]));
    }

    #[test]
    fn change_writes_only_what_differs() {
        let cmd = r#""C:\s.exe" --background"#;
        assert_eq!(change(Some(cmd), true, cmd), Change::Keep);
        assert_eq!(change(None, true, cmd), Change::Set(cmd.into()));
        assert_eq!(change(Some(r#""D:\old.exe" --background"#), true, cmd), Change::Set(cmd.into()));
        assert_eq!(change(Some(cmd), false, cmd), Change::Delete);
        assert_eq!(change(None, false, cmd), Change::Keep);
    }

    #[test]
    fn debug_builds_and_repo_builds_need_the_opt_in() {
        let installed = Path::new(r"C:\Program Files\Sweep\Sweep.exe");
        let debug = Path::new(r"C:\repos\sweep\src-tauri\target\debug\sweep.exe");
        let release = Path::new(r"C:\repos\sweep\src-tauri\Target\Release\sweep.exe");
        assert!(may_touch_registry(false, installed, None));
        assert!(!may_touch_registry(true, installed, None), "a debug build");
        assert!(!may_touch_registry(false, release, None), "a release build run from the repo");
        assert!(!may_touch_registry(false, debug, None));
        assert!(!may_touch_registry(true, debug, Some("0")));
        assert!(may_touch_registry(true, debug, Some("1")));
        assert!(may_touch_registry(false, release, Some("1")));
        let triple = Path::new(r"C:\repos\sweep\src-tauri\target\x86_64-pc-windows-msvc\release\sweep.exe");
        assert!(!may_touch_registry(false, triple, None), "a release build for a target triple");
        let custom = Path::new(r"D:\build\target\release\sweep.exe");
        assert!(!may_touch_registry(false, custom, None), "a custom target folder");
        let named = Path::new(r"C:\Program Files\Targeted\Sweep.exe");
        assert!(may_touch_registry(false, named, None), "only a folder named exactly `target`");
    }

    #[test]
    fn apply_sets_keeps_and_removes_the_value() {
        let key = crate::testutil::TestKey::new();
        let cmd = r#""C:\s.exe" --background"#;
        apply_at(&key.0, true, cmd).unwrap();
        assert_eq!(platform::user_reg_get(&key.0, RUN_VALUE).unwrap().as_deref(), Some(cmd));
        apply_at(&key.0, true, cmd).unwrap();
        apply_at(&key.0, false, cmd).unwrap();
        assert_eq!(platform::user_reg_get(&key.0, RUN_VALUE).unwrap(), None);
    }
}
