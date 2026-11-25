//! Helpers for tests that need real NTFS junctions, files and git repos.
#![cfg(test)]

use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{RwLock, RwLockReadGuard};

/// Orders process-environment changes against git spawns. A test that
/// changes the environment holds the write side (`with_env`) for as long as
/// the change lasts; every git spawn in tests (`git` below and
/// `crate::git::git`) holds the read side, so no git call sees another
/// test's temporary variable.
static ENV_LOCK: RwLock<()> = RwLock::new(());

thread_local! {
    /// True while this thread holds the write side, so its own git calls
    /// don't deadlock waiting for the read side.
    static HOLDS_ENV_WRITE: Cell<bool> = const { Cell::new(false) };
}

/// Read guard for a git spawn; `None` on the thread holding the write side.
pub fn env_read_guard() -> Option<RwLockReadGuard<'static, ()>> {
    if HOLDS_ENV_WRITE.with(Cell::get) {
        return None;
    }
    Some(ENV_LOCK.read().unwrap_or_else(|e| e.into_inner()))
}

/// Run `f` with environment variable `k` set to `v`, restoring the previous
/// value afterwards (even on panic), while no other test spawns git.
/// `f` must spawn git only on this thread (work handed to rayon or other
/// threads would wait for the read side forever), and `with_env` must not
/// be nested.
pub fn with_env<R>(k: &str, v: impl AsRef<OsStr>, f: impl FnOnce() -> R) -> R {
    struct Restore(String, Option<OsString>);
    impl Drop for Restore {
        fn drop(&mut self) {
            match self.1.take() {
                Some(v) => std::env::set_var(&self.0, v),
                None => std::env::remove_var(&self.0),
            }
            HOLDS_ENV_WRITE.with(|h| h.set(false));
        }
    }
    let _write = ENV_LOCK.write().unwrap_or_else(|e| e.into_inner());
    let _restore = Restore(k.to_string(), std::env::var_os(k));
    HOLDS_ENV_WRITE.with(|h| h.set(true));
    std::env::set_var(k, v);
    f()
}

/// Create an NTFS directory junction `link` -> `target` (no admin needed).
pub fn junction(link: &Path, target: &Path) {
    let out = Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .output()
        .expect("run mklink");
    assert!(
        out.status.success(),
        "mklink failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Write a file of `bytes` bytes, creating parent folders.
pub fn write(path: &Path, bytes: usize) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![b'x'; bytes]).unwrap();
}

/// Run git for test setup, isolated from the developer's global/system config
/// (a global excludesFile or hooksPath would otherwise break setup).
pub fn git(dir: &Path, args: &[&str]) {
    let _env = env_read_guard();
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `git init` with a local identity so commits work on any machine.
pub fn git_repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "user.name", "test"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
}

pub fn commit_all(dir: &Path) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--no-verify", "-m", "c"]);
}

/// Root for test temp folders: `%SystemDrive%\sweep-test-tmp`, outside any
/// user profile. The default temp dir sits under the profile, which may be a
/// git repo and is a protected tool area (`AppData`), so tests there would see
/// a repo or a protected path that isn't part of the test. Falls back to the
/// default temp dir only if SystemDrive is unset or the folder can't be made.
fn test_root() -> PathBuf {
    let Some(drive) = std::env::var_os("SystemDrive") else {
        panic!(r"SystemDrive is not set: tests need %SystemDrive%\sweep-test-tmp");
    };
    // "C:" + "\sweep-test-tmp": joining onto a bare "C:" would be drive-relative.
    let mut s = drive;
    s.push(r"\sweep-test-tmp");
    let root = PathBuf::from(s);
    if let Err(e) = fs::create_dir_all(&root) {
        panic!("can't create the test folder {}: {e}", root.display());
    }
    root
}

/// The 8.3 short form of an existing path (unchanged if the volume makes no
/// short names). ASCII paths only: `cmd` prints in the console code page.
pub fn short_path(p: &Path) -> PathBuf {
    assert!(p.to_string_lossy().is_ascii(), "short_path needs an ASCII path: {}", p.display());
    let out = Command::new("cmd")
        .raw_arg(format!(r#"/C for %I in ("{}") do @echo %~sI"#, p.display()))
        .output()
        .expect("run cmd");
    assert!(out.status.success(), "short name lookup failed");
    PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())
}

/// A temp dir plus its normalized (long-name, no `\\?\`) path. Use the path,
/// never `TempDir::path()`, so 8.3 short temp paths can't skew comparisons.
pub fn tmp() -> (tempfile::TempDir, std::path::PathBuf) {
    let root = test_root();
    let t = tempfile::tempdir_in(&root)
        .unwrap_or_else(|e| panic!("can't make a temp folder in {}: {e}", root.display()));
    let p = crate::sources::project::norm(t.path());
    (t, p)
}

/// Adds a deny ACE for Everyone on `path`; removed again on drop (even on
/// panic) so the temp folder can be cleaned up.
pub struct Deny(PathBuf);
impl Deny {
    pub fn new(path: &Path, rights: &str) -> Self {
        let ok = Command::new("icacls")
            .arg(path)
            .arg("/deny")
            .arg(format!("*S-1-1-0:({rights})"))
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "icacls /deny failed");
        Deny(path.to_path_buf())
    }
}
impl Drop for Deny {
    fn drop(&mut self) {
        let out = Command::new("icacls").arg(&self.0).arg("/remove:d").arg("*S-1-1-0").output();
        match out {
            Ok(o) if o.status.success() => {}
            Ok(o) => eprintln!(
                "icacls /remove:d failed on {}; the deny entry is left behind and the folder may not delete: {} {}",
                self.0.display(),
                String::from_utf8_lossy(&o.stdout).trim(),
                String::from_utf8_lossy(&o.stderr).trim()
            ),
            Err(e) => eprintln!(
                "icacls /remove:d could not run on {}; the deny entry is left behind: {e}",
                self.0.display()
            ),
        }
    }
}

/// A throwaway `HKCU\Software\SweepTest-<pid>-<n>` key, deleted (with its
/// values) on drop. Tests never write the real Run key.
pub struct TestKey(pub String);

impl TestKey {
    pub fn new() -> Self {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        TestKey(format!(r"Software\SweepTest-{}-{n}", std::process::id()))
    }
}

impl Drop for TestKey {
    fn drop(&mut self) {
        use windows::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
        let k: Vec<u16> = self.0.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, windows::core::PCWSTR(k.as_ptr()));
        }
    }
}
