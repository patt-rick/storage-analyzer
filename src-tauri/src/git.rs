//! Git questions about a candidate, answered conservatively: any doubt is an error.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::platform;
use crate::proc::{self, Output, ProcError};
use crate::sources::project::try_norm;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitBadge {
    Clean,
    Dirty,
    NoGit,
    Unknown,
    /// Not a project item (caches): git doesn't apply.
    NotApplicable,
}

#[derive(Clone, Debug)]
pub struct RepoInfo {
    pub badge: GitBadge,
    pub last_commit: Option<i64>,
    /// `HEAD` names a branch with no commits yet (a new repository, an orphan
    /// checkout, a deleted branch: other branches may have commits).
    pub no_commits: bool,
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
///
/// `safe.bareRepository=explicit` (git 2.38+, ignored before): git would
/// otherwise take a bare repository it finds by climbing from the cwd and
/// read its config; `preflight` refuses such a folder for older git.
const SAFE_CONFIG: &[&str] = &[
    "-c",
    "core.fsmonitor=",
    "-c",
    "core.useBuiltinFSMonitor=false",
    "-c",
    "safe.bareRepository=explicit",
];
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

/// An empty folder of Sweep's own (`%TEMP%\sweep-git-empty`) to run git
/// from when the question isn't about a repository: never the process cwd,
/// and never a folder a repository could be found in. `Err` if it can't be
/// made, is a link, or isn't empty.
fn safe_cwd() -> Result<&'static Path, String> {
    static DIR: std::sync::OnceLock<Result<PathBuf, String>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::temp_dir().join("sweep-git-empty");
        std::fs::create_dir_all(&d).map_err(|e| format!("can't make {}: {e}", d.display()))?;
        let d = try_norm(&d).map_err(|e| format!("can't read {}: {e}", d.display()))?;
        if platform::is_reparse(&d).unwrap_or(true) {
            return Err(format!("{} is a link", d.display()));
        }
        match std::fs::read_dir(&d).map(|mut r| r.next().is_none()) {
            Ok(true) => Ok(d),
            _ => Err(format!("{} is not empty", d.display())),
        }
    })
    .as_deref()
    .map_err(Clone::clone)
}

/// A path form git would open over the network: two leading separators
/// (`\\host\share`, `//host/share`, `\\?\UNC\...`, `\\.\...`), or a `\\?\`
/// anywhere. Leading whitespace and git's `:(optional)` prefix (2.52+,
/// stripped before the path is opened) are ignored. Any `%(...)` placeholder
/// counts too: git expands `%(prefix)/` and uses an absolute remainder as is
/// (`%(prefix)///host/share` opens `//host/share`).
fn is_network_path(v: &str) -> bool {
    let v = v.trim_start();
    let v = v.strip_prefix(":(optional)").unwrap_or(v).trim_start();
    let sep = |c: Option<char>| matches!(c, Some('\\' | '/'));
    let mut c = v.chars();
    v.starts_with("%(")
        || (sep(c.next()) && sep(c.next()))
        || v.contains(r"\\?\")
        || v.contains("//?/")
}

/// Largest pointer file (`.git` file, `commondir`) read; larger is refused.
const MAX_POINTER: u64 = 4096;

/// The trimmed text of a small pointer file (`.git` file, `commondir`). A
/// link, a non-file, an unreadable or an oversized file is an `Err`.
fn read_pointer(f: &Path) -> Result<String, String> {
    use std::io::Read as _;
    let bad = || format!("Unrecognised repository at {}", f.display());
    let md = std::fs::symlink_metadata(f).map_err(|_| bad())?;
    if !md.is_file() || platform::is_reparse(f).unwrap_or(true) {
        return Err(format!("Repository file is a link: {}", f.display()));
    }
    let mut buf = Vec::new();
    std::fs::File::open(f)
        .and_then(|h| h.take(MAX_POINTER + 1).read_to_end(&mut buf))
        .map_err(|_| bad())?;
    if buf.len() as u64 > MAX_POINTER {
        return Err(bad());
    }
    Ok(String::from_utf8(buf).map_err(|_| bad())?.trim().to_string())
}

/// `v` (from a pointer file in `base`) as a path; a network path is an `Err`.
fn local_pointer(base: &Path, v: &str, what: &str) -> Result<PathBuf, String> {
    if v.is_empty() || is_network_path(v) {
        return Err(format!("Repository {what} points git at a network path: {v}"));
    }
    let mut p = PathBuf::new();
    // `..` resolved by name, as Windows resolves it before opening anything.
    for c in base.join(v).components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                p.pop();
            }
            c => p.push(c),
        }
    }
    // Every folder on the way is checked before anything inside is opened.
    crate::safety::no_links_on_path(&p)
        .map_err(|e| format!("Repository {what} is not a plain local folder ({e}): {}", p.display()))?;
    Ok(p)
}

/// `Err` when `dir`, any entry in it or (with `deep`) below it is a link: git
/// would follow it (to a network share, say). Missing is fine.
fn no_links_in(dir: &Path, deep: bool) -> Result<(), String> {
    let refuse = |p: &Path| Err(format!("Repository holds a link: {}", p.display()));
    match platform::is_reparse(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Ok(false) => {}
        _ => return refuse(dir),
    }
    let Ok(md) = std::fs::symlink_metadata(dir) else { return refuse(dir) };
    if !md.is_dir() {
        return Ok(());
    }
    let (_, entries) = platform::list_dir(dir).map_err(|e| format!("Repository can't be read: {e}"))?;
    for e in entries {
        let p = dir.join(&e.name);
        if e.attributes & platform::ATTR_REPARSE_POINT != 0 {
            return refuse(&p);
        }
        if deep && e.attributes & platform::ATTR_DIRECTORY != 0 {
            no_links_in(&p, true)?;
        }
    }
    Ok(())
}

/// Refuse a config file git would read that includes other files or names a
/// network path. Parsed by git itself (`--no-includes`, from `safe_cwd` with
/// discovery stopped there), never scanned as raw bytes: a value can continue
/// over a backslash-newline. A link, or a file git can't parse, is an `Err`;
/// missing is fine.
fn check_config_file(f: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(f) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(format!("Repository config can't be read: {}", f.display())),
        Ok(md) if !md.is_file() || platform::is_reparse(f).unwrap_or(true) => {
            return Err(format!("Repository config is a link: {}", f.display()))
        }
        Ok(_) => {}
    }
    let cwd = safe_cwd()?;
    let Some(file) = f.to_str() else {
        return Err("repository path is not valid Unicode".into());
    };
    let ceiling = cwd.to_string_lossy();
    let args = ["config", "--no-includes", "--file", file, "-z", "--list"];
    let o = git_with(cwd, &args, &[("GIT_CEILING_DIRECTORIES", &ceiling)])
        .map_err(|e| format!("git failed: {e}"))?;
    if o.code != Some(0) {
        return Err(format!("Repository config can't be read: {}", stderr(&o)));
    }
    // Each entry is `key\nvalue\0`, or `key\0` for a key with no value.
    for e in o.stdout.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        let e = String::from_utf8_lossy(e);
        let (k, v) = e.split_once('\n').unwrap_or((&e, ""));
        // The subsection (between the first and last dot) can hold a path
        // too: `url.<base>.insteadOf` rewrites URLs to `<base>`.
        if let (Some(i), Some(j)) = (k.find('.'), k.rfind('.')) {
            if i < j && is_network_path(&k[i + 1..j]) {
                return Err(format!("Repository config points git at a network path ({k})"));
            }
        }
        let k = k.to_ascii_lowercase();
        if k.starts_with("include.") || k.starts_with("includeif.") {
            return Err(format!("Repository config includes other files ({k})"));
        }
        // A promisor remote makes git fetch missing objects on demand; only
        // git 2.44+ can be told not to (`GIT_NO_LAZY_FETCH`).
        let promisor = k == "extensions.partialclone" || (k.starts_with("remote.") && k.ends_with(".promisor"));
        if promisor && git_version().is_none_or(|v| v < (2, 44)) {
            return Err(format!("Repository fetches missing objects on demand ({k})"));
        }
        if is_network_path(v) {
            return Err(format!("Repository config points git at a network path ({k})"));
        }
    }
    Ok(())
}

/// Refuse a git dir that borrows objects (`objects/info/alternates`, any
/// target), shares a network common dir, or has a config `check_config_file`
/// refuses (`config`, `config.worktree`; in it and in its common dir).
///
/// Links: none on the way to it, none among its entries, none in `info`,
/// `objects/info`, `objects/pack` and anywhere under `refs` (what
/// `rev-parse`/`ls-files` read). Loose objects are checked by `repo_info`
/// (`objects_have_no_links`; `GitCache`: once per git dir per scan). Returns the git dir and
/// its common dir.
fn check_git_dir(g: &Path) -> Result<Vec<PathBuf>, String> {
    crate::safety::no_links_on_path(g)
        .map_err(|e| format!("Repository folder is not a plain local folder ({e}): {}", g.display()))?;
    let absent = |p: &Path| match std::fs::symlink_metadata(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(format!("Repository borrows objects from elsewhere: {}", p.display())),
    };
    let commondir = g.join("commondir");
    let common = match std::fs::symlink_metadata(&commondir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        _ => Some(local_pointer(g, &read_pointer(&commondir)?, "commondir")?),
    };
    let mut dirs = vec![g.to_path_buf()];
    dirs.extend(common);
    for d in &dirs {
        no_links_in(d, false)?;
        no_links_in(&d.join("info"), false)?;
        no_links_in(&d.join("objects"), false)?;
        no_links_in(&d.join("objects/info"), false)?;
        no_links_in(&d.join("objects/pack"), false)?;
        no_links_in(&d.join("refs"), true)?;
        absent(&d.join("objects/info/alternates"))?;
        check_config_file(&d.join("config"))?;
        check_config_file(&d.join("config.worktree"))?;
    }
    Ok(dirs)
}

/// No link anywhere under the `objects` of `dirs` (loose objects included).
fn objects_have_no_links(dirs: &[PathBuf]) -> Result<(), String> {
    dirs.iter().try_for_each(|d| no_links_in(&d.join("objects"), true))
}

/// Does `a` look like a git dir git would take as a bare repository: a
/// `HEAD`, `objects` and `refs` (in any form), or a `commondir`
/// (a linked worktree's git dir)? Anything there that can't be read, other
/// than "not found", counts as present.
fn looks_like_git_dir(a: &Path) -> bool {
    // Any form counts: Git for Windows only checks that `objects` and
    // `refs` exist (files and links pass).
    let any = |name: &str| {
        !matches!(std::fs::symlink_metadata(a.join(name)), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    };
    (any("HEAD") && any("objects") && any("refs")) || any("commondir")
}

/// Checks made before git runs at all for `dir`: no repository git could
/// read from `dir` may make it open a file over the network (which sends the
/// user's NTLM hash to the host named) or a file these checks didn't read.
/// For every ancestor's `.git`: a link is refused; a `.git` file's `gitdir:`
/// must be local; then `check_git_dir`. Every ancestor, not only the
/// innermost: git climbs past a `.git` it doesn't recognise. An ancestor
/// that is itself a git dir (`looks_like_git_dir`) is refused too.
pub fn preflight(dir: &Path) -> Result<(), String> {
    preflight_dirs(dir).map(drop)
}

/// `preflight`, returning every git dir (and common dir) it checked.
fn preflight_dirs(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut checked = Vec::new();
    let d = try_norm(dir).map_err(|e| format!("folder can't be read: {e}"))?;
    for a in d.ancestors() {
        if looks_like_git_dir(a) {
            return Err(format!("Inside a bare repository or git folder: {}", a.display()));
        }
        let m = a.join(".git");
        let md = match std::fs::symlink_metadata(&m) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(format!("Unrecognised repository at {}", a.display())),
            Ok(md) => md,
        };
        if md.file_type().is_symlink() || platform::is_reparse(&m).unwrap_or(true) {
            return Err(format!("Repository marker is a link: {}", m.display()));
        }
        let g = if md.is_dir() {
            m
        } else {
            let text = read_pointer(&m)?;
            let Some(v) = text.strip_prefix("gitdir:") else {
                return Err(format!("Unrecognised repository at {}", a.display()));
            };
            local_pointer(a, v.trim(), ".git file")?
        };
        checked.extend(check_git_dir(&g)?);
    }
    Ok(checked)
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
    preflight(dir)?;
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
/// Asked from `safe_cwd`, never the process cwd (which could be anywhere).
fn git_version() -> Option<(u32, u32)> {
    static V: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
    *V.get_or_init(|| {
        let cwd = safe_cwd().ok()?;
        let ceiling = cwd.to_string_lossy();
        let o = git_with(cwd, &["version"], &[("GIT_CEILING_DIRECTORIES", &ceiling)])
            .ok()
            .filter(|o| o.code == Some(0))?;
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
/// A repository `preflight` refuses, or with a link among its objects, is
/// `Unknown`, and git isn't run in it.
#[cfg(test)]
pub fn repo_info(top: &Path) -> RepoInfo {
    repo_info_with(top, objects_have_no_links)
}

/// `repo_info`, with `objects` checking the loose objects of the git dirs.
fn repo_info_with(top: &Path, objects: impl Fn(&[PathBuf]) -> Result<(), String>) -> RepoInfo {
    let ok = preflight_dirs(top).and_then(|dirs| objects(&dirs));
    if ok.is_err() {
        return RepoInfo { badge: GitBadge::Unknown, last_commit: None, no_commits: false };
    }
    let (badge, last_commit) = (badge(top), last_commit(top));
    let no_commits = badge == GitBadge::Unknown && last_commit.is_none() && head_is_unborn(top);
    RepoInfo { badge, last_commit, no_commits }
}

/// `HEAD` is a branch name (`symbolic-ref`) that doesn't resolve
/// (`rev-parse --verify` exits 1): the current branch has no commits yet.
fn head_is_unborn(top: &Path) -> bool {
    let code = |args: &[&str]| git(top, args).ok().and_then(|o| o.code);
    code(&["symbolic-ref", "--quiet", "HEAD"]) == Some(0)
        && code(&["rev-parse", "--verify", "--quiet", "HEAD"]) == Some(1)
}

/// Per-scan cache of `repo_info` by repo top-level, and of each git dir's
/// loose-object check (`objects_have_no_links`): an outer git dir (a home
/// folder repo, say) is shared by every repo inside it, so its objects are
/// walked at most once per scan.
#[derive(Default)]
pub struct GitCache {
    repos: Mutex<HashMap<PathBuf, RepoInfo>>,
    objects: Mutex<HashMap<PathBuf, Arc<ObjectsCheck>>>,
}

/// One git dir's loose-object check, filled by the first thread to ask.
type ObjectsCheck = OnceLock<Result<(), String>>;

/// Cache key for a git dir: its exact path. `Path` equality and hashing
/// already treat `/` and `\` alike on Windows, and compare the raw wide
/// characters, so no lossy string is involved (two names with different
/// unpaired surrogates stay distinct). No case folding: Rust's folding
/// isn't NTFS's (`k` and the Kelvin sign U+212A fold together but are
/// distinct folders), and a shared key would reuse another dir's "no
/// links". A dir spelled two ways is just walked twice.
fn objects_key(dir: &Path) -> PathBuf {
    dir.to_path_buf()
}

impl GitCache {
    pub fn repo_info(&self, top: &Path) -> RepoInfo {
        if let Some(r) = self.repos.lock().unwrap().get(top) {
            return r.clone();
        }
        let r = repo_info_with(top, |dirs| dirs.iter().try_for_each(|d| self.objects_checked(d)));
        self.repos.lock().unwrap().insert(top.to_path_buf(), r.clone());
        r
    }

    /// `objects_have_no_links` for one git dir, remembered by its exact
    /// path (`objects_key`). One walk per dir: a second thread asking for
    /// the same dir waits for the first one's answer.
    fn objects_checked(&self, dir: &Path) -> Result<(), String> {
        let cell = self.objects.lock().unwrap().entry(objects_key(dir)).or_default().clone();
        cell.get_or_init(|| objects_have_no_links(&[dir.to_path_buf()])).clone()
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
            // The repo-level refusal aside (`preflight`), git itself must not
            // fetch either: ask it directly, past the refusal.
            let direct_badge = badge(&r);
            let direct_last = last_commit(&r);
            assert!(!marker.exists(), "{scheme}: a lazy fetch ran a repo-configured command");
            assert_ne!(direct_badge, GitBadge::Clean, "{scheme}");
            assert_eq!(direct_last, None, "{scheme}");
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
    fn git_version_is_known() {
        // Asked from Sweep's own empty folder; every supported git answers.
        assert!(git_version().is_some());
        assert!(safe_cwd().unwrap().is_absolute());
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

    /// A UNC path that names a share this machine doesn't have: the tests
    /// only ever store it as a string, and git must never open it.
    const UNC: &str = r"\\localhost\sweep-no-such-share\x";

    /// A committed repo at `root\repo` with an ignored, untracked `dist`.
    fn plain_repo(root: &Path) -> PathBuf {
        let r = root.join("repo");
        git_repo(&r);
        fs::write(r.join(".gitignore"), "dist/\n").unwrap();
        write(&r.join("a.txt"), 1);
        commit_all(&r);
        write(&r.join("dist/x"), 1);
        r
    }

    /// `toplevel(dir)`'s error; panics if `dir` was answered.
    fn refused(dir: &Path) -> String {
        match toplevel(dir) {
            Err(e) => e,
            other => panic!("{} was not refused: {other:?}", dir.display()),
        }
    }

    #[test]
    fn network_path_forms_are_recognised() {
        for v in [r"\\host\s\x", "//host/s/x", r"\/host/s", r"\\?\UNC\host\s", r"\\.\UNC\host\s", r"x\\?\UNC\h\s", " \\\\host\\s", r":(optional)\\host\s", ":(optional) //host/s", "%(prefix)///host/s", r"%(prefix)/\\host\s", ":(optional)%(prefix)///host/s"] {
            assert!(is_network_path(v), "{v}");
        }
        for v in [r"C:\x", "/c/x", r"\x\y", "x", "https://example.com/x", r"..\x", ""] {
            assert!(!is_network_path(v), "{v}");
        }
    }

    #[test]
    fn repo_config_naming_other_files_or_network_paths_is_refused() {
        // Any include (even a local one: its target isn't checked) and any
        // value that is a network path: git would open it, sending the
        // user's NTLM hash to whoever the path names.
        for (k, v) in [
            ("include.path", "local.inc"),
            ("includeIf.gitdir:C:/.path", "local.inc"),
            ("core.excludesFile", UNC),
            ("core.attributesFile", "//localhost/sweep-no-such-share/x"),
            ("core.hooksPath", r"C:\x\\?\UNC\localhost\sweep-no-such-share"),
        ] {
            let (_t, root) = tmp();
            let r = plain_repo(&root);
            run_git(&r, &["config", k, v]);
            refused(&r.join("dist"));
            assert_eq!(repo_info(&r).badge, GitBadge::Unknown, "{k}");
        }
    }

    #[test]
    fn a_prefix_path_cannot_reach_a_network_share() {
        // git expands `%(prefix)/` and uses an absolute remainder as is:
        // `%(prefix)///host/share` opens `//host/share` over SMB.
        let (_t, root) = tmp();
        let r = plain_repo(&root);
        run_git(&r, &["config", "core.excludesFile", "%(prefix)///localhost/sweep-no-such-share/x"]);
        refused(&r.join("dist"));
        assert_eq!(repo_info(&r).badge, GitBadge::Unknown);
    }

    #[test]
    fn a_continued_line_cannot_hide_a_network_path() {
        // `key = \` + newline continues the value: a raw-byte scan of the
        // file would see no line whose value starts with `//`.
        let (_t, root) = tmp();
        let r = plain_repo(&root);
        let cfg = r.join(".git/config");
        let mut s = fs::read_to_string(&cfg).unwrap();
        s.push_str("[core]\n\texcludesFile = \\\n//localhost/sweep-no-such-share/x\n");
        fs::write(&cfg, s).unwrap();
        refused(&r.join("dist"));
        assert_eq!(repo_info(&r).badge, GitBadge::Unknown);
    }

    #[test]
    fn worktree_config_naming_a_network_path_is_refused() {
        let (_t, root) = tmp();
        let r = plain_repo(&root);
        fs::write(r.join(".git/config.worktree"), format!("[core]\n\texcludesFile = {}\n", UNC.replace('\\', "\\\\")))
            .unwrap();
        refused(&r.join("dist"));
    }

    #[test]
    fn git_file_pointing_at_a_network_path_is_refused() {
        // Read by the very first git call (`rev-parse`): refused before it.
        for v in [UNC, "//localhost/sweep-no-such-share/x", r"\\?\UNC\localhost\sweep-no-such-share\x", r"\\.\UNC\localhost\s\x"] {
            let (_t, root) = tmp();
            let p = root.join("p");
            write(&p.join("dist/x"), 1);
            fs::write(p.join(".git"), format!("gitdir: {v}\n")).unwrap();
            let e = refused(&p.join("dist"));
            assert!(e.contains("network"), "{v}: {e}");
        }
    }

    #[test]
    fn commondir_pointing_at_a_network_path_is_refused() {
        let (_t, root) = tmp();
        let r = plain_repo(&root);
        run_git(&r, &["worktree", "add", "-q", "../wt"]);
        let wt = root.join("wt");
        fs::write(r.join(".git/worktrees/wt/commondir"), format!("{UNC}\n")).unwrap();
        let e = refused(&wt);
        assert!(e.contains("network"), "{e}");
    }

    #[test]
    fn borrowed_objects_are_refused() {
        // `objects/info/alternates` makes git open other object stores (any
        // path, network included): never followed.
        let (_t, root) = tmp();
        let r = plain_repo(&root);
        fs::write(r.join(".git/objects/info/alternates"), r"C:\nowhere\objects").unwrap();
        refused(&r.join("dist"));
        assert_eq!(repo_info(&r).badge, GitBadge::Unknown);
    }

    #[test]
    fn git_marker_that_is_a_link_is_refused() {
        let (_t, root) = tmp();
        let r = plain_repo(&root);
        fs::rename(r.join(".git"), root.join("store")).unwrap();
        crate::testutil::junction(&r.join(".git"), &root.join("store"));
        refused(&r.join("dist"));
    }

    #[test]
    fn a_bare_repository_above_a_folder_is_never_read() {
        // git finds a bare repo by climbing (reading its config, includes
        // and all) though no `.git` is anywhere on the path; `rev-parse
        // --show-toplevel` then fails, which must never read as "no repo".
        let (_t, root) = tmp();
        let bare = root.join("foo");
        fs::create_dir_all(&bare).unwrap();
        run_git(&bare, &["init", "-q", "--bare"]);
        write(&bare.join("p/node_modules/a.js"), 1);
        let e = refused(&bare.join("p"));
        assert!(e.contains("bare"), "{e}");
        refused(&bare);
        // A linked worktree's git dir (a `commondir` file) is one too.
        let (_t2, root) = tmp();
        let g = root.join("g");
        write(&g.join("commondir"), 1);
        write(&g.join("p/x"), 1);
        assert!(refused(&g.join("p")).contains("bare"));
        // Git for Windows only asks that `objects` and `refs` exist: plain
        // files, or links, are enough.
        for kind in ["files", "junctions"] {
            let (_t3, root) = tmp();
            let f = root.join("f");
            fs::create_dir_all(&f).unwrap();
            fs::write(f.join("HEAD"), "ref: refs/heads/main
").unwrap();
            for n in ["objects", "refs"] {
                if kind == "files" {
                    fs::write(f.join(n), "").unwrap();
                } else {
                    fs::create_dir_all(root.join(format!("{n}-real"))).unwrap();
                    crate::testutil::junction(&f.join(n), &root.join(format!("{n}-real")));
                }
            }
            write(&f.join("p/x"), 1);
            assert!(refused(&f.join("p")).contains("bare"), "{kind}");
        }
    }

    #[test]
    fn a_url_rewrite_naming_a_network_path_is_refused() {
        // The network path is in the key: `url.<base>.insteadOf`.
        let (_t, root) = tmp();
        let r = plain_repo(&root);
        run_git(&r, &["config", "url.//localhost/sweep-no-such-share/.insteadOf", "x:"]);
        assert!(refused(&r.join("dist")).contains("network"));
    }

    #[test]
    fn a_promisor_remote_is_refused_where_git_can_fetch_on_demand() {
        // Before git 2.44 nothing turns the on-demand fetch off.
        let (_t, root) = tmp();
        let r = plain_repo(&root);
        run_git(&r, &["config", "remote.origin.url", "https://example.invalid/x"]);
        run_git(&r, &["config", "remote.origin.promisor", "true"]);
        if git_version().is_some_and(|v| v >= (2, 44)) {
            eprintln!("note: git 2.44+ here; lazy fetches are off, the refusal isn't needed");
            return;
        }
        refused(&r.join("dist"));
        let (_t2, root) = tmp();
        let r = plain_repo(&root);
        run_git(&r, &["config", "extensions.partialClone", "origin"]);
        refused(&r.join("dist"));
    }

    #[test]
    fn objects_key_is_the_exact_path() {
        // `k` and the Kelvin sign fold together in Rust, not on NTFS.
        assert_ne!(objects_key(Path::new("C:\\x\\k")), objects_key(Path::new("C:\\x\\\u{212A}")));
        assert_ne!(objects_key(Path::new("C:\\x\\k")), objects_key(Path::new("C:\\x\\K")));
        assert_eq!(objects_key(Path::new("C:/x/k")), objects_key(Path::new("C:\\x\\k")));
    }

    #[cfg(windows)]
    #[test]
    fn objects_key_keeps_distinct_unpaired_surrogates_apart() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        let dir = |unit: u16| {
            let mut w: Vec<u16> = "C:\\x\\".encode_utf16().collect();
            w.push(unit);
            PathBuf::from(OsString::from_wide(&w))
        };
        assert_ne!(objects_key(&dir(0xD800)), objects_key(&dir(0xD801)));
        assert_eq!(objects_key(&dir(0xD800)), objects_key(&dir(0xD800)));
    }

    #[test]
    fn cache_walks_each_git_dirs_loose_objects_once() {
        // An outer git dir is shared by every repo inside it: its loose
        // objects (180k in a home folder repo) are walked once per scan.
        let (_t, root) = tmp();
        let r = plain_repo(&root);
        let inner = r.join("inner");
        git_repo(&inner);
        write(&inner.join("a.txt"), 1);
        commit_all(&inner);
        let cache = GitCache::default();
        assert_ne!(cache.repo_info(&r).badge, GitBadge::Unknown);
        // A link deep in the outer loose objects, planted after the walk:
        // the cached walk is reused, a fresh one sees it.
        let head = git_out(&r, &["rev-parse", "HEAD"], "");
        fs::create_dir_all(root.join("store")).unwrap();
        crate::testutil::junction(&r.join(".git").join("objects").join(&head[..2]).join("sub"), &root.join("store"));
        assert_eq!(cache.repo_info(&inner).badge, GitBadge::Clean);
        assert_eq!(repo_info(&inner).badge, GitBadge::Unknown);
        assert_eq!(GitCache::default().repo_info(&inner).badge, GitBadge::Unknown);
    }

    #[test]
    fn links_inside_the_git_dir_are_refused() {
        // git follows them (to a network share, say) reading refs, packs
        // or loose objects.
        let link = |from: &Path, store: &Path| {
            fs::rename(from, store).unwrap();
            crate::testutil::junction(from, store);
        };
        for sub in ["refs", "refs/heads", "objects/pack", "info"] {
            let (_t, root) = tmp();
            let r = plain_repo(&root);
            let d = r.join(".git").join(sub.replace('/', "\\"));
            fs::create_dir_all(&d).unwrap();
            link(&d, &root.join("store"));
            refused(&r.join("dist"));
            assert_eq!(repo_info(&r).badge, GitBadge::Unknown, "{sub}");
        }
        // A loose object's fan-out folder: read by `cat-file`/`diff-index`.
        let (_t, root) = tmp();
        let r = plain_repo(&root);
        let head = git_out(&r, &["rev-parse", "HEAD"], "");
        link(&r.join(".git").join("objects").join(&head[..2]), &root.join("store"));
        let info = repo_info(&r);
        assert_eq!((info.badge, info.last_commit), (GitBadge::Unknown, None));
        // A link on the way to a `.git` file's git dir.
        let (_t, root) = tmp();
        let r = plain_repo(&root);
        fs::create_dir_all(root.join("real")).unwrap();
        fs::rename(r.join(".git"), root.join("real/g")).unwrap();
        crate::testutil::junction(&r.join("sub"), &root.join("real"));
        fs::write(r.join(".git"), "gitdir: sub/g
").unwrap();
        refused(&r.join("dist"));
    }

    #[test]
    fn worktrees_and_plain_repos_still_work() {
        let (_t, root) = tmp();
        let r = plain_repo(&root);
        run_git(&r, &["config", "core.excludesFile", r"C:\local\ignore"]);
        assert!(toplevel(&r.join("dist")).unwrap().unwrap().ends_with("repo"));
        assert_eq!(tracks_anything(&r, &r.join("dist")), Ok(false));
        assert_eq!(repo_info(&r).badge, GitBadge::Clean);
        run_git(&r, &["worktree", "add", "-q", "../wt"]);
        let wt = root.join("wt");
        write(&wt.join("dist/x"), 1);
        let top = toplevel(&wt.join("dist")).unwrap().unwrap();
        assert!(top.ends_with("wt"));
        assert_eq!(tracks_anything(&top, &wt.join("dist")), Ok(false));
        assert_eq!(repo_info(&top).badge, GitBadge::Clean);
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
