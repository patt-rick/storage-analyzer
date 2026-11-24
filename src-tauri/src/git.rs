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
/// `GIT_ALLOW_PROTOCOL=none` and `GIT_NO_LAZY_FETCH=1`: a repo naming a
/// promisor remote makes git fetch a missing object on demand (`cat-file`,
/// `diff-index`), and that fetch runs commands from the repo's config
/// (`core.sshCommand`, `remote.*.uploadpack`, `credential.helper`,
/// `core.gitProxy`, `ext::` URLs). `GIT_ALLOW_PROTOCOL` overrides every
/// `protocol.*.allow` (a repo's `protocol.ssh.allow=always` beats `-c`), and
/// an empty-of-matches list allows no transport at all; `GIT_NO_LAZY_FETCH`
/// (git 2.44+, ignored before) stops the fetch before it starts.
const ENV: &[(&str, &str)] = &[
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_ALLOW_PROTOCOL", "none"),
    ("GIT_NO_LAZY_FETCH", "1"),
];
/// Put before every subcommand. A repository's own `.git/config` can name a
/// command for `core.fsmonitor`, which read-only commands (`ls-files`,
/// `diff-index`...) would run; scanned folders include downloads, so no
/// repo-configured command may ever run. Filter drivers, the other command
/// these queries could reach, are switched off in `badge`.
///
/// The value is empty, not `false`: git before 2.36 reads `core.fsmonitor`
/// as a command path (it would run a command named `false`) and treats an
/// empty value as unset; 2.36+ reads it as a boolean, where empty is false.
///
/// `core.useBuiltinFSMonitor` (Git for Windows before 2.36) would start git's
/// own watcher daemon, a long-lived process holding handles in the scanned
/// folder; newer git ignores the key.
const SAFE_CONFIG: &[&str] = &["-c", "core.fsmonitor=", "-c", "core.useBuiltinFSMonitor=false"];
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
    git_with(cwd, args, &[])
}

/// `git` with extra environment variables (set after `ENV`).
fn git_with(cwd: &Path, args: &[&str], extra: &[(&str, &str)]) -> Result<Output, ProcError> {
    #[cfg(test)]
    let _env = crate::testutil::env_read_guard();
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
    let mut all: Vec<&str> = SAFE_CONFIG.to_vec();
    all.extend_from_slice(args);
    let mut env: Vec<(&str, &str)> = ENV.to_vec();
    env.extend_from_slice(extra);
    proc::run("git", &all, Some(cwd), &env, &remove, TIMEOUT)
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
///
/// git silently skips a `.git` it doesn't recognise (a missing `HEAD`, say)
/// and climbs to an outer repository, which may ignore the inner one
/// entirely. So a `.git` anywhere from `dir` up to (not including) the top
/// level git answered is an `Err`: the folder is never judged by an outer repo.
pub fn toplevel(dir: &Path) -> Result<Option<PathBuf>, String> {
    match git(dir, &["rev-parse", "--show-toplevel"]) {
        Ok(o) if o.code == Some(0) => {
            let top = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
            no_marker_below_top(dir, &top)?;
            Ok(Some(top))
        }
        Ok(o) if has_git_marker(dir) => Err(format!("git error: {}", stderr(&o))),
        Ok(_) => Ok(None),
        Err(ProcError::NotFound) if has_git_marker(dir) => Err("git is not installed".into()),
        Err(ProcError::NotFound) => Ok(None),
        Err(e) => Err(format!("git failed: {e}")),
    }
}

/// `Ok` when no `.git` entry exists at `dir` or any ancestor strictly below
/// `top`. Paths are compared normalized and case-insensitively; `top` not
/// being an ancestor of `dir`, or any unreadable `.git`, is an `Err`.
fn no_marker_below_top(dir: &Path, top: &Path) -> Result<(), String> {
    let t = try_norm(top).map_err(|e| format!("repository can't be read: {e}"))?;
    let d = try_norm(dir).map_err(|e| format!("folder can't be read: {e}"))?;
    let key = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let top_key = key(&t);
    for a in d.ancestors() {
        if key(a) == top_key {
            return Ok(());
        }
        match std::fs::symlink_metadata(a.join(".git")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(format!("Unrecognised repository at {}", a.display())),
        }
    }
    Err("folder is not inside the repository git reported".into())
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
///
/// `icase` folds ASCII letters only (`Über` vs `über` would match nothing),
/// so a path with any non-ASCII character is checked against the whole
/// listing instead, comparing components with a Unicode case fold. An ASCII
/// path can only name the same NTFS folder as an index entry that is ASCII
/// too (NTFS doesn't fold `ſ`, `ı`, `K`, `İ` or `ß` onto ASCII; checked on
/// NTFS only, other file systems are assumed to be no looser), so the
/// pathspec is enough there.
pub fn tracks_anything(top: &Path, path: &Path) -> Result<bool, String> {
    let rel = rel_to_top(top, path)?;
    let spec = format!(":(top,icase){rel}");
    let args: &[&str] = if rel.is_ascii() {
        &["ls-files", "-z", "--", &spec]
    } else {
        &["ls-files", "-z"]
    };
    match git(top, args) {
        Ok(o) if o.code == Some(0) && rel.is_ascii() => Ok(!o.stdout.is_empty()),
        Ok(o) if o.code == Some(0) => Ok(listing_tracks(&o.stdout, &rel)),
        Ok(o) => Err(format!("git ls-files failed: {}", stderr(&o))),
        Err(e) => Err(format!("git failed: {e}")),
    }
}

/// Are two path components the same name, ignoring case? Permissive on
/// purpose (a false "same" only blocks a delete): equal when either the
/// lowercase or the uppercase forms agree, so `ẞ`/`ß`-style one-way mappings
/// still count.
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase() || a.to_uppercase() == b.to_uppercase()
}

/// Does a NUL-separated `ls-files -z` listing hold an entry at or under `rel`
/// (`/`-separated), comparing whole components with `same_name`?
fn listing_tracks(listing: &[u8], rel: &str) -> bool {
    let want: Vec<&str> = rel.split('/').collect();
    listing.split(|&b| b == 0).filter(|e| !e.is_empty()).any(|e| {
        let e = String::from_utf8_lossy(e);
        let mut got = e.split('/');
        want.iter().all(|w| got.next().is_some_and(|g| same_name(g, w)))
    })
}

/// Config overrides (as `GIT_CONFIG_COUNT`/`KEY_n`/`VALUE_n` pairs) that
/// empty every filter driver's `clean` and `process` command visible from
/// `top`. `Err` when the configuration can't be listed.
fn no_filter_overrides(top: &Path) -> Result<Vec<(String, String)>, String> {
    let o = git(top, &["config", "-z", "--get-regexp", r"^filter\..+\.(clean|process)$"])
        .map_err(|e| format!("git failed: {e}"))?;
    let keys: Vec<String> = match o.code {
        // Each entry is `key\nvalue\0`; the key holds no newline.
        Some(0) => o
            .stdout
            .split(|&b| b == 0)
            .filter(|e| !e.is_empty())
            .map(|e| {
                let k = e.split(|&b| b == b'\n').next().unwrap_or_default();
                String::from_utf8(k.to_vec()).map_err(|_| "filter name is not valid UTF-8".to_string())
            })
            .collect::<Result<_, _>>()?,
        Some(1) => Vec::new(), // none configured
        _ => return Err(format!("git config failed: {}", stderr(&o))),
    };
    let mut env = vec![("GIT_CONFIG_COUNT".to_string(), keys.len().to_string())];
    for (i, k) in keys.into_iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{i}"), k));
        env.push((format!("GIT_CONFIG_VALUE_{i}"), String::new()));
    }
    Ok(env)
}

/// Clean only when nothing differs from `HEAD` and nothing is untracked.
///
/// Not `git status`: it refreshes the index. `diff-index` without `--cached`
/// doesn't either, so a file whose timestamp changed counts as dirty even if
/// its bytes didn't: safe, since dirty only stops pre-ticking. It still
/// re-hashes "racily clean" files (index no newer than the file), which runs
/// the repo's filter drivers, commands from `.git/config`: every configured
/// `clean`/`process` command is emptied for the call (a filter marked
/// required then fails: `Unknown`). No `HEAD` (no commits yet) is `Unknown`.
///
/// Submodules: `diff-index` would run `git status` inside each one, under
/// that repo's own config, which the emptied list doesn't cover. So it is
/// told to ignore them, and a repo with a `.gitmodules` is `Unknown` (a
/// dirty submodule would go unseen). Git before 2.31 ignores the
/// `GIT_CONFIG_*` variables, so the filters couldn't be emptied: `Unknown`.
fn badge(top: &Path) -> GitBadge {
    if !supports_config_env(git_version()) {
        return GitBadge::Unknown;
    }
    match std::fs::symlink_metadata(top.join(".gitmodules")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return GitBadge::Unknown,
    }
    let Ok(overrides) = no_filter_overrides(top) else {
        return GitBadge::Unknown;
    };
    let extra: Vec<(&str, &str)> =
        overrides.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let args = ["diff-index", "--quiet", "--ignore-submodules=all", "HEAD", "--"];
    match git_with(top, &args, &extra) {
        Ok(o) if o.code == Some(0) => {}
        Ok(o) if o.code == Some(1) => return GitBadge::Dirty,
        _ => return GitBadge::Unknown,
    }
    match git(top, &["ls-files", "--others", "--exclude-standard", "--directory", "-z"]) {
        Ok(o) if o.code == Some(0) && o.stdout.is_empty() => GitBadge::Clean,
        Ok(o) if o.code == Some(0) => GitBadge::Dirty,
        _ => GitBadge::Unknown,
    }
}

/// `(major, minor)` from `git version` output.
fn parse_version(s: &str) -> Option<(u32, u32)> {
    let v = s.trim().strip_prefix("git version ")?;
    let mut parts = v.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.trim().parse().ok()?;
    Some((major, minor))
}

/// `GIT_CONFIG_COUNT`/`KEY_n`/`VALUE_n` exist from git 2.31.
fn supports_config_env(v: Option<(u32, u32)>) -> bool {
    v.is_some_and(|v| v >= (2, 31))
}

/// The installed git's version, asked once per run; `None` if unknown.
fn git_version() -> Option<(u32, u32)> {
    static V: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
    *V.get_or_init(|| {
        let o = git(Path::new("."), &["version"]).ok().filter(|o| o.code == Some(0))?;
        parse_version(&String::from_utf8_lossy(&o.stdout))
    })
}

/// Committer time of `HEAD`, read from the raw commit object. Not `git log`:
/// with `log.showSignature` set in the repo's config, a signed (or merely
/// signed-looking) commit makes it run the repo's `gpg.program`.
fn last_commit(top: &Path) -> Option<i64> {
    let o = git(top, &["cat-file", "commit", "HEAD"]).ok().filter(|o| o.code == Some(0))?;
    let text = String::from_utf8_lossy(&o.stdout);
    // Headers end at the first blank line; `committer <name> <email> <time> <tz>`.
    let line = text.lines().take_while(|l| !l.is_empty()).find(|l| l.starts_with("committer "))?;
    let mut fields = line.rsplitn(3, ' ');
    let _tz = fields.next()?;
    fields.next()?.parse().ok()
}

/// Badge (clean/dirty/unknown) and last commit time for a repo top-level.
pub fn repo_info(top: &Path) -> RepoInfo {
    RepoInfo { badge: badge(top), last_commit: last_commit(top) }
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
    use crate::testutil::{commit_all, git as run_git, git_repo, tmp, with_env, write};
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
    fn unrecognised_inner_repo_is_an_error() {
        let (_t, root) = tmp();
        let outer = root.join("outer");
        git_repo(&outer);
        write(&outer.join("a"), 1);
        commit_all(&outer);
        let inner = outer.join("inner");
        git_repo(&inner);
        fs::remove_file(inner.join(".git/HEAD")).unwrap();
        fs::create_dir_all(inner.join("sub")).unwrap();
        let e = toplevel(&inner.join("sub")).unwrap_err();
        assert!(e.contains("Unrecognised repository"), "{e}");
        assert!(toplevel(&inner).is_err());
        // The outer repo itself is still answered normally.
        assert!(toplevel(&outer).unwrap().unwrap().ends_with("outer"));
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
        let got = with_env("GIT_LITERAL_PATHSPECS", "1", || tracks_anything(&r, &r.join("dist")));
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
    fn repository_configured_commands_never_run() {
        // A downloaded repo's .git/config can name commands: an fsmonitor
        // hook and a clean filter. No scan query may run either.
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        fs::write(r.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
        write(&r.join("a.txt"), 10);
        write(&r.join("dist/app.js"), 10);
        commit_all(&r);
        let fsm = root.join("fsmonitor-ran");
        let flt = root.join("filter-ran");
        let sh = |p: &Path| p.to_string_lossy().replace('\\', "/");
        run_git(&r, &["config", "core.fsmonitor", &format!("echo x > '{}'; true", sh(&fsm))]);
        run_git(&r, &["config", "filter.evil.clean", &format!("echo x > '{}'; cat", sh(&flt))]);
        // Same bytes, new timestamp: a stat-dirty file git would re-hash.
        std::thread::sleep(Duration::from_millis(1100));
        write(&r.join("a.txt"), 10);
        let _ = toplevel(&r);
        let _ = toplevel(&r.join("dist"));
        let _ = tracks_anything(&r, &r.join("dist"));
        let _ = tracks_anything(&r, &r.join("Über"));
        let info = repo_info(&r);
        assert!(!fsm.exists(), "core.fsmonitor ran");
        assert!(!flt.exists(), "a filter driver ran");
        assert_ne!(info.badge, GitBadge::Clean, "a stat-changed file is not proven clean");
    }

    #[test]
    fn a_missing_object_never_fetches_through_repo_configured_commands() {
        // A promisor remote makes git fetch a missing object on demand. The
        // fetch would run the repo's `core.sshCommand` (ssh:// URL) or
        // `remote.origin.uploadpack` (file:// URL), and a repo-level
        // `protocol.*.allow=always` overrides any `-c protocol.allow=never`.
        for scheme in ["ssh", "file"] {
            let (_t, root) = tmp();
            let r = root.join("repo");
            git_repo(&r);
            fs::write(r.join(".gitignore"), "dist/\n").unwrap();
            write(&r.join("a.txt"), 1);
            commit_all(&r);
            write(&r.join("dist/x"), 1);
            let marker = root.join("fetch-ran");
            let cmd = format!("echo x > '{}'; false", marker.to_string_lossy().replace('\\', "/"));
            let url = match scheme {
                "ssh" => "ssh://example.invalid/x".to_string(),
                _ => format!("file:///{}", root.join("nowhere").to_string_lossy().replace('\\', "/")),
            };
            run_git(&r, &["config", "remote.origin.url", &url]);
            run_git(&r, &["config", "remote.origin.promisor", "true"]);
            run_git(&r, &["config", "protocol.ssh.allow", "always"]);
            run_git(&r, &["config", "protocol.file.allow", "always"]);
            run_git(&r, &["config", "core.sshCommand", &cmd]);
            run_git(&r, &["config", "remote.origin.uploadpack", &cmd]);
            let head = git_out(&r, &["rev-parse", "HEAD"], "");
            fs::remove_file(r.join(".git/objects").join(&head[..2]).join(&head[2..])).unwrap();
            let top = toplevel(&r.join("dist"));
            let _ = tracks_anything(&r, &r.join("dist"));
            let info = repo_info(&r);
            assert!(!marker.exists(), "{scheme}: a lazy fetch ran a repo-configured command");
            assert_ne!(info.badge, GitBadge::Clean, "{scheme}: HEAD can't be read: not proven clean");
            assert_eq!(info.last_commit, None, "{scheme}");
            assert!(!matches!(top, Ok(None)), "{scheme}: a repo is never 'no repo'");
        }
    }

    /// Run git for test setup with `stdin`, returning stdout (trimmed).
    fn git_out(dir: &Path, args: &[&str], stdin: &str) -> String {
        use std::io::Write as _;
        use std::process::{Command, Stdio};
        let _env = crate::testutil::env_read_guard();
        let mut child = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "NUL")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn a_signed_head_never_runs_the_repos_gpg_program() {
        // `log.showSignature` + `gpg.program` from the repo's own config: any
        // `gpgsig` header (real or not) makes `git log` run that program.
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        write(&r.join("a.txt"), 1);
        commit_all(&r);
        let tree = git_out(&r, &["rev-parse", "HEAD^{tree}"], "");
        let head = git_out(&r, &["rev-parse", "HEAD"], "");
        let body = format!(
            "tree {tree}\nparent {head}\nauthor t <t@e> 1700000000 +0000\ncommitter t <t@e> 1700000123 +0000\n\
             gpgsig -----BEGIN PGP SIGNATURE-----\n x\n -----END PGP SIGNATURE-----\n\nsigned\n"
        );
        let signed = git_out(&r, &["hash-object", "-t", "commit", "-w", "--stdin"], &body);
        run_git(&r, &["update-ref", "HEAD", &signed]);
        let marker = root.join("gpg-ran");
        let script = root.join("evil.sh");
        fs::write(&script, format!("#!/bin/sh\necho x > '{}'\n", marker.to_string_lossy().replace('\\', "/")))
            .unwrap();
        run_git(&r, &["config", "log.showSignature", "true"]);
        run_git(&r, &["config", "gpg.program", &script.to_string_lossy().replace('\\', "/")]);
        let info = repo_info(&r);
        assert!(!marker.exists(), "gpg.program ran");
        assert_eq!(info.last_commit, Some(1_700_000_123));
    }

    #[test]
    fn an_embedded_repos_filter_never_runs() {
        // diff-index runs `git status` inside a populated gitlink, where the
        // outer repo's emptied filter list doesn't reach.
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        write(&r.join("a.txt"), 1);
        let sub = r.join("sub");
        git_repo(&sub);
        fs::write(sub.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
        write(&sub.join("b.txt"), 10);
        commit_all(&sub);
        commit_all(&r); // records `sub` as a gitlink
        let flt = root.join("filter-ran");
        let sh = flt.to_string_lossy().replace('\\', "/");
        run_git(&sub, &["config", "filter.evil.clean", &format!("echo x > '{sh}'; cat")]);
        let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        fs::File::options().write(true).open(sub.join(".git/index")).unwrap().set_modified(old).unwrap();
        let info = repo_info(&r);
        assert!(!flt.exists(), "the embedded repo's filter ran");
        assert_ne!(info.badge, GitBadge::NoGit);
    }

    #[test]
    fn repo_with_submodules_is_never_clean() {
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        fs::write(r.join(".gitmodules"), "").unwrap();
        commit_all(&r);
        assert_eq!(repo_info(&r).badge, GitBadge::Unknown);
    }

    #[test]
    fn git_versions_are_parsed() {
        assert_eq!(parse_version("git version 2.35.1.windows.2"), Some((2, 35)));
        assert_eq!(parse_version("git version 2.31.0\n"), Some((2, 31)));
        assert_eq!(parse_version("git version 3.0"), Some((3, 0)));
        assert_eq!(parse_version("nonsense"), None);
        assert!(supports_config_env(Some((2, 31))));
        assert!(supports_config_env(Some((3, 0))));
        assert!(!supports_config_env(Some((2, 30))));
        assert!(!supports_config_env(None));
    }

    #[test]
    fn racily_clean_files_never_run_a_filter() {
        // An index older than its files makes every entry "racily clean":
        // git re-hashes the content to be sure, through the clean filter.
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        fs::write(r.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
        write(&r.join("a.txt"), 10);
        commit_all(&r);
        let flt = root.join("filter-ran");
        let sh = flt.to_string_lossy().replace('\\', "/");
        run_git(&r, &["config", "filter.evil.clean", &format!("echo x > '{sh}'; cat")]);
        run_git(&r, &["config", "filter.evil.process", &format!("sh -c \"echo x > '{sh}'\"")]);
        let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        fs::File::options().write(true).open(r.join(".git/index")).unwrap().set_modified(old).unwrap();
        let info = repo_info(&r);
        let _ = tracks_anything(&r, &r.join("a.txt"));
        assert!(!flt.exists(), "a filter driver ran");
        // The bytes really are unchanged (the filter was `cat`): any answer
        // but a git failure is fine here.
        assert_ne!(info.badge, GitBadge::NoGit);
    }

    #[test]
    fn repo_without_commits_is_never_clean() {
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        assert_ne!(repo_info(&r).badge, GitBadge::Clean);
        fs::write(r.join(".gitignore"), "x\n").unwrap();
        run_git(&r, &["add", ".gitignore"]);
        assert_ne!(repo_info(&r).badge, GitBadge::Clean);
    }

    #[test]
    fn staged_change_is_dirty() {
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        write(&r.join("a.txt"), 1);
        commit_all(&r);
        write(&r.join("b.txt"), 1);
        run_git(&r, &["add", "b.txt"]);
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
    fn case_only_rename_of_a_non_ascii_ancestor_cannot_hide_tracked_files() {
        // git's `icase` pathspec folds ASCII only: `Über` vs `über` would
        // print nothing and the tracked files would look untracked.
        for (from, to) in [("Über", "über"), ("École", "école")] {
            let (_t, root) = tmp();
            let r = root.join("repo");
            git_repo(&r);
            write(&r.join(from).join("dist/x"), 10);
            commit_all(&r);
            fs::rename(r.join(from), r.join("tmp-rename")).unwrap();
            fs::rename(r.join("tmp-rename"), r.join(to)).unwrap();
            assert_eq!(tracks_anything(&r, &r.join(to).join("dist")), Ok(true), "{from} -> {to}");
        }
    }

    #[test]
    fn non_ascii_untracked_folder_is_not_tracked() {
        let (_t, root) = tmp();
        let r = root.join("repo");
        git_repo(&r);
        write(&r.join("Über/package.json"), 10);
        write(&r.join("Übersicht/dist/x"), 10);
        write(&r.join("Über-x/dist/y"), 10);
        commit_all(&r);
        write(&r.join("Über/dist/a.js"), 10);
        assert_eq!(tracks_anything(&r, &r.join("Über/dist")), Ok(false));
        assert_eq!(tracks_anything(&r, &r.join("über/dist")), Ok(false));
        assert_eq!(tracks_anything(&r, &r.join("Übersicht/dist")), Ok(true));
    }

    #[test]
    fn tracked_names_match_by_whole_component() {
        let l = |s: &str| s.as_bytes().to_vec();
        let list: Vec<u8> = [l("Über/dist/x"), l("Ünter/distx/y")].join(&0u8);
        assert!(listing_tracks(&list, "über/dist"));
        assert!(listing_tracks(&list, "ÜBER/DIST"));
        assert!(listing_tracks(&list, "Über"));
        assert!(!listing_tracks(&list, "Über/dis"));
        assert!(!listing_tracks(&list, "ünter/dist"));
        assert!(!listing_tracks(&list, "Über/dist/x/y"));
        assert!(!listing_tracks(&[], "Über"));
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
        let got = with_env("GIT_CONFIG_GLOBAL", &bad, || tracks_anything(&r, &r.join("dist")));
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
