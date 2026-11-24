//! Helpers for tests that need real NTFS junctions, files and git repos.
#![cfg(test)]

use std::fs;
use std::path::Path;
use std::process::Command;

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
fn test_root() -> std::path::PathBuf {
    if let Some(drive) = std::env::var_os("SystemDrive") {
        // "C:" + "\sweep-test-tmp": joining onto a bare "C:" would be drive-relative.
        let mut s = drive;
        s.push(r"\sweep-test-tmp");
        let root = std::path::PathBuf::from(s);
        if fs::create_dir_all(&root).is_ok() {
            return root;
        }
    }
    std::env::temp_dir()
}

/// A temp dir plus its normalized (long-name, no `\\?\`) path. Use the path,
/// never `TempDir::path()`, so 8.3 short temp paths can't skew comparisons.
pub fn tmp() -> (tempfile::TempDir, std::path::PathBuf) {
    let t = tempfile::tempdir_in(test_root()).unwrap();
    let p = crate::sources::project::norm(t.path());
    (t, p)
}
