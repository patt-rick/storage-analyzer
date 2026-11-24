//! Git questions about a candidate, answered conservatively: any doubt is an error.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::proc::{self, Output, ProcError};
use crate::sources::project::try_norm;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitBadge {
    Clean,
    Dirty,
    NoGit,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct RepoInfo {
    pub badge: GitBadge,
    pub last_commit: Option<i64>,
}

const TIMEOUT: Duration = Duration::from_secs(60);
const ENV: &[(&str, &str)] = &[("GIT_OPTIONAL_LOCKS", "0"), ("GIT_TERMINAL_PROMPT", "0")];
/// Is `name` a git variable (`GIT_` prefix, any case)?
fn is_git_var(name: &OsStr) -> bool {
    name.to_string_lossy()
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("GIT_"))
}

/// Every inherited `GIT_*` variable is removed before `ENV` is applied: such
/// variables can point git at another repo (`GIT_DIR`), change how pathspecs
/// match (`GIT_LITERAL_PATHSPECS=1` makes tracked files look untracked) or
/// inject config. Removing all of them, not a hand-written list, means a
/// variable nobody thought of can't change the answer. A git variable whose
/// name isn't valid Unicode can't be removed by name: an error.
fn git(cwd: &Path, args: &[&str]) -> Result<Output, ProcError> {
    let mut remove: Vec<String> = Vec::new();
    for (k, _) in std::env::vars_os() {
        if is_git_var(&k) {
            match k.into_string() {
                Ok(s) => remove.push(s),
                Err(k) => {
                    return Err(ProcError::Io(std::io::Error::other(format!(
                        "can't clear environment variable {}",
                        k.to_string_lossy()
                    ))))
                }
            }
        }
    }
    let remove: Vec<&str> = remove.iter().map(String::as_str).collect();
    proc::run("git", args, Some(cwd), ENV, &remove, TIMEOUT)
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).trim().to_string()
}

/// Is there a `.git` (folder or file) at `dir` or above? Only "not found"
/// counts as absent; any other error (access denied...) counts as present.
pub fn has_git_marker(dir: &Path) -> bool {
    dir.ancestors().any(|a| match std::fs::symlink_metadata(a.join(".git")) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    })
}

/// The innermost repository containing `dir`. `Ok(None)` = not in a repo.
/// Any git failure where a `.git` exists is an `Err` (never "no repo").
pub fn toplevel(dir: &Path) -> Result<Option<PathBuf>, String> {
    match git(dir, &["rev-parse", "--show-toplevel"]) {
        Ok(o) if o.code == Some(0) => {
            Ok(Some(PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())))
        }
        Ok(o) if has_git_marker(dir) => Err(format!("git error: {}", stderr(&o))),
        Ok(_) => Ok(None),
        Err(ProcError::NotFound) if has_git_marker(dir) => Err("git is not installed".into()),
        Err(ProcError::NotFound) => Ok(None),
        Err(e) => Err(format!("git failed: {e}")),
    }
}

/// `path` relative to `top`, `/`-separated, judged on normalized paths with a
/// case-insensitive prefix. Not strictly inside `top`, or not expressible as
/// a pathspec, is an `Err`.
fn rel_to_top(top: &Path, path: &Path) -> Result<String, String> {
    let t = try_norm(top).map_err(|e| format!("repository can't be read: {e}"))?;
    let p = try_norm(path).map_err(|e| format!("folder can't be read: {e}"))?;
    let t: Vec<Component> = t.components().collect();
    let p: Vec<Component> = p.components().collect();
    let same = |a: &Component, b: &Component| {
        a.as_os_str().to_string_lossy().to_lowercase()
            == b.as_os_str().to_string_lossy().to_lowercase()
    };
    if p.len() <= t.len() || !t.iter().zip(&p).all(|(a, b)| same(a, b)) {
        return Err("folder is not inside its repository".into());
    }
    let mut parts = Vec::new();
    for c in &p[t.len()..] {
        match c {
            Component::Normal(s) => match s.to_str() {
                Some(s) => parts.push(s),
                None => return Err("folder name is not valid Unicode".into()),
            },
            _ => return Err("folder path is not plain".into()),
        }
    }
    Ok(parts.join("/"))
}

/// Does git track any file inside `path`, in the repository whose top level is
/// `top`? Run from the top level with a whole-path, case-insensitive pathspec:
/// a pathspec relative to a subfolder cwd matches that cwd's prefix
/// case-sensitively, so an ancestor renamed only in case (`Web` -> `web`)
/// would hide tracked files.
pub fn tracks_anything(top: &Path, path: &Path) -> Result<bool, String> {
    let rel = rel_to_top(top, path)?;
    let spec = format!(":(top,icase){rel}");
    match git(top, &["ls-files", "-z", "--", &spec]) {
        Ok(o) if o.code == Some(0) => Ok(!o.stdout.is_empty()),
        Ok(o) => Err(format!("git ls-files failed: {}", stderr(&o))),
        Err(e) => Err(format!("git failed: {e}")),
    }
}

/// Badge (clean/dirty/unknown) and last commit time for a repo top-level.
pub fn repo_info(top: &Path) -> RepoInfo {
    let badge = match git(top, &["status", "--porcelain", "--untracked-files=normal"]) {
        Ok(o) if o.code == Some(0) => {
            if o.stdout.iter().all(u8::is_ascii_whitespace) {
                GitBadge::Clean
            } else {
                GitBadge::Dirty
            }
        }
        _ => GitBadge::Unknown,
    };
    let last_commit = git(top, &["log", "-1", "--format=%ct"])
        .ok()
        .filter(|o| o.code == Some(0))
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok());
    RepoInfo { badge, last_commit }
}

/// Per-scan cache of `repo_info` by repo top-level.
#[derive(Default)]
pub struct GitCache {
    repos: Mutex<HashMap<PathBuf, RepoInfo>>,
}

impl GitCache {
    pub fn repo_info(&self, top: &Path) -> RepoInfo {
        if let Some(r) = self.repos.lock().unwrap().get(top) {
            return r.clone();
        }
        let r = repo_info(top);
        self.repos.lock().unwrap().insert(top.to_path_buf(), r.clone());
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{commit_all, git as run_git, git_repo, tmp, write};
    use std::fs;

    #[test]
    fn tracked_dist_is_detected() {
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        write(&r.join("dist/app.js"), 10);
        commit_all(&r);
        assert_eq!(tracks_anything(&r, &r.join("dist")), Ok(true));
    }

    #[test]
    fn ignored_dist_is_not_tracked() {
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        fs::write(r.join(".gitignore"), "dist/\n").unwrap();
        commit_all(&r);
        write(&r.join("dist/app.js"), 10);
        assert_eq!(tracks_anything(&r, &r.join("dist")), Ok(false));
    }

    #[test]
    fn force_added_file_under_ignored_folder_is_detected() {
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        fs::write(r.join(".gitignore"), "dist/\n").unwrap();
        write(&r.join("dist/keep.txt"), 10);
        run_git(&r, &["add", "-f", "dist/keep.txt"]);
        commit_all(&r);
        assert_eq!(tracks_anything(&r, &r.join("dist")), Ok(true));
    }

    #[test]
    fn tracked_check_ignores_case() {
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        write(&r.join("dist/app.js"), 10);
        commit_all(&r);
        assert_eq!(tracks_anything(&r, &r.join("DIST")), Ok(true));
    }

    #[test]
    fn nested_repo_is_judged_by_the_inner_repo() {
        let (_t, root) = tmp();
        let outer = root.join("outer");
        git_repo(&outer);
        fs::write(outer.join(".gitignore"), "inner/\n").unwrap();
        commit_all(&outer);
        let inner = outer.join("inner");
        git_repo(&inner);
        write(&inner.join("dist/app.js"), 10);
        commit_all(&inner);
        assert_eq!(tracks_anything(&inner, &inner.join("dist")), Ok(true));
        let top = toplevel(&inner).unwrap().unwrap();
        assert!(top.ends_with("inner"));
    }

    #[test]
    fn no_repo_is_none() {
        let (_t, root) = tmp();
        if has_git_marker(&root) {
            // The test folder sits inside a repo on this machine: "no repo"
            // can't be checked, but it must never be the answer here.
            eprintln!("note: the test folder is inside a git repo on this machine");
            assert!(!matches!(toplevel(&root), Ok(None)));
            return;
        }
        assert_eq!(toplevel(&root), Ok(None));
    }

    #[test]
    fn broken_git_marker_is_an_error() {
        let (_t, root) = tmp();
        fs::write(root.join(".git"), "garbage").unwrap();
        assert!(toplevel(&root).is_err());
    }

    #[test]
    fn inherited_literal_pathspecs_cannot_hide_tracked_files() {
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        write(&r.join("dist/a"), 10);
        commit_all(&r);
        // Only this test sets this variable; restore whatever was there.
        const K: &str = "GIT_LITERAL_PATHSPECS";
        let prev = std::env::var_os(K);
        std::env::set_var(K, "1");
        let got = tracks_anything(&r, &r.join("dist"));
        match prev {
            Some(v) => std::env::set_var(K, v),
            None => std::env::remove_var(K),
        }
        assert_eq!(got, Ok(true));
    }

    #[test]
    fn badge_and_last_commit() {
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        write(&r.join("a.txt"), 1);
        commit_all(&r);
        let info = repo_info(&r);
        assert_eq!(info.badge, GitBadge::Clean);
        assert!(info.last_commit.unwrap() > 1_600_000_000);
        write(&r.join("new.txt"), 1);
        assert_eq!(repo_info(&r).badge, GitBadge::Dirty);
    }

    #[test]
    fn case_only_rename_of_an_ancestor_cannot_hide_tracked_files() {
        // Index holds `Web/dist/x`; on disk the folder is now `web`.
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        write(&r.join("Web/dist/x"), 10);
        commit_all(&r);
        // Case-only renames need a detour on NTFS.
        fs::rename(r.join("Web"), r.join("tmp-rename")).unwrap();
        fs::rename(r.join("tmp-rename"), r.join("web")).unwrap();
        assert_eq!(tracks_anything(&r, &r.join("web/dist")), Ok(true));
    }

    #[test]
    fn any_inherited_git_variable_is_stripped() {
        // A variable not on any hand-written list: a bad global config file
        // would make git fail (or worse, change what it answers).
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        write(&r.join("dist/a"), 10);
        commit_all(&r);
        let bad = root.join("bad.gitconfig");
        fs::write(&bad, "this is [not config\n").unwrap();
        // Only this test sets this variable; restore whatever was there.
        const K: &str = "GIT_CONFIG_GLOBAL";
        let prev = std::env::var_os(K);
        std::env::set_var(K, &bad);
        let got = tracks_anything(&r, &r.join("dist"));
        match prev {
            Some(v) => std::env::set_var(K, v),
            None => std::env::remove_var(K),
        }
        assert_eq!(got, Ok(true));
    }

    #[test]
    fn folder_outside_the_repo_is_an_error() {
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        write(&r.join("a"), 1);
        commit_all(&r);
        write(&root.join("other/x"), 1);
        assert!(tracks_anything(&r, &root.join("other")).is_err());
        assert!(tracks_anything(&r, &r).is_err());
        assert!(tracks_anything(&r, &r.join("missing")).is_err());
    }

    #[test]
    fn git_variables_are_recognized_in_any_case() {
        for k in ["GIT_DIR", "git_dir", "Git_Anything_New", "GIT_"] {
            assert!(is_git_var(OsStr::new(k)), "{k}");
        }
        for k in ["GIT", "MYGIT_DIR", "PATH", "", "GI"] {
            assert!(!is_git_var(OsStr::new(k)), "{k}");
        }
    }
}
