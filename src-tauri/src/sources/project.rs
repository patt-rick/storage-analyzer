//! Project-folder walker: finds rule folders with a marker beside them and
//! never descends into them, into links, or into protected/tool areas.
//! `ProjectSource` puts it behind the `Source` trait.

use std::collections::HashSet;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rayon::prelude::*;

use crate::defaults;
use crate::delete;
use crate::exclude::Excluder;
use crate::git::GitCache;
use crate::model::{Candidate, CandidateKind, CleanOutcome};
use crate::platform::{self, ATTR_DIRECTORY, ATTR_REPARSE_POINT};
use crate::rules;
use crate::safety;
use crate::size::{self, Measured};
use super::{ScanCtx, Source};

/// Canonical long-name form without the `\\?\` prefix: resolves 8.3 short
/// names, `subst`/mapped drives, case and `/`. Fails if the path can't be
/// resolved (e.g. doesn't exist or can't be opened).
pub fn try_norm(p: &Path) -> std::io::Result<PathBuf> {
    let c = fs::canonicalize(p)?;
    let s = c.to_string_lossy();
    Ok(if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        c
    })
}

/// `try_norm`, or the path unchanged if it can't be resolved. Safety checks
/// that must not judge an un-normalized path use `try_norm` instead.
pub fn norm(p: &Path) -> PathBuf {
    try_norm(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Lowercased, backslash-separated, trailing-backslash key for prefix tests.
/// Callers pass normalized paths (`norm`), or paths built from one by `join`.
fn key(p: &Path) -> String {
    let mut s = p.to_string_lossy().replace('/', "\\").to_lowercase();
    if !s.ends_with('\\') {
        s.push('\\');
    }
    s
}

/// Where a path lies among the others: in the same folder as an earlier one
/// (equal keys), or strictly inside another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Same(usize),
    Inside(usize),
}

/// For each path, the outermost path of the list it lies strictly inside, or
/// the first-listed path equal to it (by index; that one is inside no other
/// and equal to none listed before it), or `None`. Compared on whole
/// components, case-insensitively (callers pass normalized paths).
/// Overlapping roots (one inside a `target`) can report a folder inside
/// another candidate; deleting both would overlap. Equal paths are one
/// folder: a row inside them points at the first-listed.
pub fn outermost_container(paths: &[PathBuf]) -> Vec<Option<Container>> {
    let keys: Vec<String> = paths.iter().map(|p| key(p)).collect();
    let mut order: Vec<usize> = (0..keys.len()).collect();
    // Stable: equal keys keep their listed order, so the first-listed leads.
    order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
    // Sorted, everything under a key follows it in one run: compare each
    // key with the last one kept.
    let mut outer = vec![None; paths.len()];
    let mut kept: Option<usize> = None;
    for i in order {
        let k = keys[i].as_str();
        match kept {
            Some(top) if k == keys[top] => outer[i] = Some(Container::Same(top)),
            Some(top) if k.starts_with(keys[top].as_str()) => outer[i] = Some(Container::Inside(top)),
            _ => kept = Some(i),
        }
    }
    outer
}

/// Path exclusions as the user typed them: trimmed, blank entries dropped (a
/// blank entry would key as `\`, a prefix of every UNC path).
fn user_paths(path_exclusions: &[String]) -> Vec<PathBuf> {
    path_exclusions
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// Everything the walker and safety checks must stay out of.
pub struct SkipSet {
    prefixes: Vec<String>,
    names: Excluder,
    /// The folder holding user profiles (`C:\Users`). Inside every profile,
    /// dot-folders, `AppData` and `scoop` are tool areas.
    users_root: Option<String>,
}

impl SkipSet {
    /// Prefixes and `users_root` are normalized here, so they may be written
    /// in any form (short names, `/`, other case).
    pub fn new(
        path_prefixes: impl IntoIterator<Item = PathBuf>,
        name_patterns: &[String],
        users_root: Option<PathBuf>,
    ) -> Self {
        SkipSet {
            prefixes: path_prefixes.into_iter().map(|p| key(&norm(&p))).collect(),
            names: Excluder::new(name_patterns),
            users_root: users_root.map(|p| key(&norm(&p))),
        }
    }

    /// Protected roots and tool areas from the environment, plus the user's
    /// path and name exclusions.
    pub fn standard(path_exclusions: &[String], name_exclusions: &[String]) -> Self {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let mut prefixes: Vec<PathBuf> = [
            "WINDIR",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramW6432",
            "ProgramData",
            "APPDATA",
            "LOCALAPPDATA",
        ]
        .iter()
        .filter_map(|k| env(k))
        .collect();
        prefixes.extend(user_paths(path_exclusions));
        let users_root = env("USERPROFILE").and_then(|p| p.parent().map(Path::to_path_buf));
        SkipSet::new(prefixes, name_exclusions, users_root)
    }

    /// Only the user's own exclusions: no protected roots, no tool areas. For
    /// sources allowed into tool areas at exact known locations (caches);
    /// never for the project walker.
    pub fn user_only(path_exclusions: &[String], name_exclusions: &[String]) -> Self {
        SkipSet::new(user_paths(path_exclusions), name_exclusions, None)
    }

    /// Is `p` (normalized) at or under a skipped prefix, or in a tool area?
    pub fn skips_path(&self, p: &Path) -> bool {
        let k = key(p);
        self.prefixes.iter().any(|pre| k.starts_with(pre)) || self.in_tool_area(&k)
    }

    pub fn skips_name(&self, name: &str) -> bool {
        self.names.matches(name)
    }

    /// Does a name exclusion match any component of `p` (normalized)? An
    /// exclusion on a folder covers everything below it.
    pub fn skips_any_name(&self, p: &Path) -> bool {
        p.components().any(|c| self.skips_name(&c.as_os_str().to_string_lossy()))
    }

    /// `<users_root>\<profile>\<x>\…` where `x` is a dot-folder, `AppData` or `scoop`.
    fn in_tool_area(&self, k: &str) -> bool {
        let Some(users) = &self.users_root else { return false };
        let Some(rest) = k.strip_prefix(users.as_str()) else { return false };
        let mut parts = rest.split('\\');
        let (Some(_profile), Some(x)) = (parts.next(), parts.next()) else { return false };
        !x.is_empty() && (x.starts_with('.') || x == "appdata" || x == "scoop")
    }
}

pub struct Found {
    pub path: PathBuf,
}

#[derive(Default)]
pub struct WalkStats {
    pub skipped_unreadable: AtomicU64,
}

pub fn find_candidates(
    roots: &[PathBuf],
    skip: &SkipSet,
    cancel: &AtomicBool,
    stats: &WalkStats,
    on_found: &(dyn Fn(Found) + Sync),
) {
    roots.par_iter().for_each(|r| {
        // Judge the root as given, before `norm` (which follows links): a root
        // that is, or sits under, a junction or symlink is never walked.
        if under_link(r) {
            return;
        }
        let r = norm(r);
        // And as resolved: a `subst` drive root isn't judged above (volume
        // roots never are), but its real path may sit under a link, e.g. a
        // mounted folder or a cloud-sync folder that `norm` doesn't resolve.
        if under_link(&r) {
            return;
        }
        let inside_never_descend = r
            .components()
            .any(|c| rules::never_descend(&c.as_os_str().to_string_lossy()));
        if skip.skips_path(&r)
            || inside_never_descend
            || inside_tool_install(&r)
            || platform::is_reparse(&r).unwrap_or(true)
        {
            return;
        }
        walk(&r, skip, cancel, stats, on_found);
    });
}

/// Is `p` or any ancestor a reparse point (or unreadable)? Volume roots
/// (`C:\`, `\\srv\share\`) are not judged: they are never links themselves.
fn under_link(p: &Path) -> bool {
    p.ancestors()
        .filter(|a| a.parent().is_some())
        .any(|a| platform::is_reparse(a).unwrap_or(true))
}

/// Is `p`, or a folder above it, a conda install or environment?
fn inside_tool_install(p: &Path) -> bool {
    p.ancestors()
        .any(|a| fs::symlink_metadata(a.join(rules::CONDA_META)).is_ok_and(|m| m.is_dir() || m.is_symlink()))
}

fn walk(
    dir: &Path,
    skip: &SkipSet,
    cancel: &AtomicBool,
    stats: &WalkStats,
    on_found: &(dyn Fn(Found) + Sync),
) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let entries: Vec<fs::DirEntry> = match fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(Result::ok).collect(),
        Err(_) => {
            stats.skipped_unreadable.fetch_add(1, Ordering::Relaxed);
            return;
        }
    };
    // Attributes per entry; only FILES count as markers (a folder named
    // `package.json` must not).
    let mut infos: Vec<(PathBuf, String, u32)> = Vec::with_capacity(entries.len());
    for e in &entries {
        // DirEntry::metadata does not follow links on Windows.
        let Ok(md) = e.metadata() else {
            stats.skipped_unreadable.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        infos.push((
            e.path(),
            e.file_name().to_string_lossy().into_owned(),
            md.file_attributes(),
        ));
    }
    // A conda install or environment: nothing in it is a project's.
    let dir_names = infos.iter().filter(|(_, _, a)| a & ATTR_DIRECTORY != 0).map(|(_, n, _)| n.as_str());
    if rules::is_tool_install(dir_names) {
        return;
    }
    let file_names: Vec<&str> = infos
        .iter()
        .filter(|(_, _, a)| a & ATTR_DIRECTORY == 0)
        .map(|(_, n, _)| n.as_str())
        .collect();
    let mut subdirs = Vec::new();
    for (path, name, attrs) in &infos {
        if attrs & ATTR_DIRECTORY == 0 || attrs & ATTR_REPARSE_POINT != 0 {
            continue;
        }
        if skip.skips_name(name) || skip.skips_path(path) {
            continue;
        }
        if let Some(rule) = rules::rule_for(name) {
            if rule.marker_present(file_names.iter().copied()) {
                on_found(Found { path: path.clone() });
                continue;
            }
        }
        if rules::never_descend(name) {
            continue;
        }
        subdirs.push(path.clone());
    }
    subdirs
        .par_iter()
        .for_each(|d| walk(d, skip, cancel, stats, on_found));
}

pub const PNPM_NOTE: &str =
    "Shared with the pnpm store: deleting it may free little while the store remains";

/// Project build folders under the user's roots.
pub struct ProjectSource {
    roots: Vec<PathBuf>,
    skip: SkipSet,
    /// Repo facts, cached for one scan or shared by every item of one clean.
    git: Arc<GitCache>,
    /// Delete or recycle (Recycle Bin mode).
    mode: delete::Mode,
}

impl ProjectSource {
    pub fn new(roots: Vec<PathBuf>, skip: SkipSet, git: Arc<GitCache>) -> Self {
        ProjectSource { roots, skip, git, mode: delete::Mode::Permanent }
    }

    pub fn with_mode(self, mode: delete::Mode) -> Self {
        ProjectSource { mode, ..self }
    }
}

/// What a fresh measurement rules out: a repository somewhere inside, or a
/// subfolder that can't be listed (a repository could hide in one).
fn refusal(m: &Measured) -> Option<&'static str> {
    if m.has_git {
        Some("Contains a git repository")
    } else if m.unreadable > 0 {
        Some("Part of it can't be read")
    } else {
        None
    }
}

pub fn build_candidate(path: &Path, skip: &SkipSet, git: &GitCache, now: i64, age_days: u32) -> Candidate {
    let a = safety::assess(path, skip, git);
    let unknown_reason = a.unknown_reason.clone();
    let project = path.parent().unwrap_or(path);
    let id = path.to_string_lossy().into_owned();
    let mut c = Candidate {
        id: id.clone(),
        kind: CandidateKind::ProjectFolder,
        path: id,
        folder: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        project: project.to_string_lossy().into_owned(),
        size: None,
        badge: a.badge,
        last_touched: defaults::last_touched(project, a.last_commit),
        eligible: a.eligible.is_ok(),
        reason: a.eligible.err(),
        note: None,
        pre_ticked: false,
        tick_reason: None,
        canonical: fs::canonicalize(path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        docker: None,
    };
    defaults::apply_tick(&mut c, now, age_days);
    // "Git state unknown" made specific when it can be (a repository with
    // no commits on the current branch).
    if c.tick_reason.as_deref() == Some(defaults::GIT_UNKNOWN) {
        if let Some(why) = unknown_reason {
            c.tick_reason = Some(why);
        }
    }
    c
}

impl Source for ProjectSource {
    fn kind(&self) -> CandidateKind {
        CandidateKind::ProjectFolder
    }

    fn detect(&self, ctx: &ScanCtx, found: &(dyn Fn(Candidate) + Sync)) {
        // Overlapping roots reach the same folder twice: assess it once.
        let ids = Mutex::new(HashSet::new());
        find_candidates(&self.roots, &self.skip, ctx.cancel, ctx.stats, &|f: Found| {
            if !ids.lock().unwrap().insert(f.path.to_string_lossy().into_owned()) {
                return;
            }
            found(build_candidate(&f.path, &self.skip, &self.git, ctx.now, ctx.age_days));
        });
    }

    fn after_measure(&self, c: &mut Candidate, m: &Measured, _now: i64, _age_days: u32) -> Option<&'static str> {
        if m.pnpm {
            c.note = Some(PNPM_NOTE.to_string());
        }
        // The tick doesn't depend on the size: left as detected (re-ticking
        // here would lose the unborn-HEAD reason set by `build_candidate`).
        refusal(m)
    }

    fn excluded_now(&self, c: &Candidate) -> bool {
        let path = norm(Path::new(&c.path));
        self.skip.skips_path(&path) || self.skip.skips_any_name(&path) || self.skip.skips_name(&c.folder)
    }

    fn clean(&self, c: &Candidate, dry_run: bool) -> CleanOutcome {
        let path = Path::new(&c.path);
        let skipped = |r: &str| CleanOutcome::Skipped { reason: r.to_string() };
        if let Err(reason) = safety::still_same_folder(path, &c.canonical) {
            return skipped(reason);
        }
        if let Err(reason) = safety::assess(path, &self.skip, &self.git).eligible {
            return CleanOutcome::Skipped { reason };
        }
        // Fresh measurement; it also re-checks for a repository at any depth,
        // and for subfolders it can't list.
        let Some(m) = size::measure_alone(path) else {
            return skipped("Can't be read right now");
        };
        if let Some(reason) = refusal(&m) {
            return skipped(reason);
        }
        // The checks above (git, a full measure) can take tens of seconds:
        // re-check the folder and its ancestors for links right before
        // deleting. A gap remains between this check and `delete_tree`; there
        // `remove_dir_all` removes a link swapped in at the top as a link,
        // never following it, but an ancestor swapped in that window is
        // resolved by name.
        if let Err(reason) = safety::still_same_folder(path, &c.canonical) {
            return skipped(reason);
        }
        if dry_run {
            return CleanOutcome::DryRun { bytes: m.bytes, note: None };
        }
        delete::counted(path, m.bytes, self.mode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{junction, tmp, write};
    use std::fs;
    use std::sync::Mutex;

    fn find(roots: &[PathBuf], skip: &SkipSet) -> Vec<PathBuf> {
        let out = Mutex::new(Vec::new());
        let stats = WalkStats::default();
        find_candidates(roots, skip, &AtomicBool::new(false), &stats, &|f: Found| {
            out.lock().unwrap().push(f.path)
        });
        let mut v = out.into_inner().unwrap();
        v.sort();
        v
    }

    fn none() -> SkipSet {
        SkipSet::new(Vec::<PathBuf>::new(), &[], None)
    }

    #[test]
    fn nested_paths_are_found_by_prefix_of_whole_components() {
        let p = |s: &str| PathBuf::from(s);
        let all = [
            p(r"C:\a\target"),
            p(r"C:\a\TARGET\sub\node_modules"),
            p(r"C:\a\target-x\dist"),
            p(r"C:\a\b\dist"),
            p(r"C:\a\b\dist\c\node_modules"),
        ];
        let outer = outermost_container(&all);
        let inside = |i| Some(Container::Inside(i));
        assert_eq!(outer, vec![None, inside(0), None, None, inside(3)]);
        assert!(outermost_container(&[]).is_empty());
    }

    #[test]
    fn equal_paths_are_duplicates_of_the_first_listed() {
        let p = |s: &str| PathBuf::from(s);
        let same = |i| Some(Container::Same(i));
        let inside = |i| Some(Container::Inside(i));
        // A row inside the folder points at the first-listed of the equal paths.
        let all = [p(r"C:\a\b\x"), p(r"C:\a\b"), p(r"c:\A/B\"), p(r"C:\a\B")];
        assert_eq!(outermost_container(&all), vec![inside(1), None, same(1), same(1)]);
        let all = [p(r"C:\a\B"), p(r"C:\a\b\x"), p(r"C:\a\b")];
        assert_eq!(outermost_container(&all), vec![None, inside(0), same(0)]);
    }

    #[test]
    fn norm_strips_verbatim_prefix_and_keeps_missing_paths() {
        let (_t, root) = tmp();
        assert!(!root.to_string_lossy().starts_with(r"\\?\"));
        let missing = root.join("nope");
        assert_eq!(norm(&missing), missing);
    }

    #[test]
    fn finds_marked_folder_and_stops_there() {
        let (_t, root) = tmp();
        let p = root.join("proj");
        write(&p.join("package.json"), 2);
        write(&p.join("node_modules/pkg/package.json"), 2);
        write(&p.join("node_modules/pkg/node_modules/x/a.js"), 2);
        assert_eq!(find(std::slice::from_ref(&root), &none()), vec![p.join("node_modules")]);
    }

    #[test]
    fn unmarked_rule_folder_is_walked_not_reported() {
        let (_t, root) = tmp();
        let b = root.join("build");
        write(&b.join("tool/Cargo.toml"), 2);
        write(&b.join("tool/target/x.o"), 2);
        assert_eq!(find(std::slice::from_ref(&root), &none()), vec![b.join("tool").join("target")]);
    }

    #[test]
    fn never_enters_unmarked_node_modules() {
        let (_t, root) = tmp();
        let nm = root.join("node_modules");
        write(&nm.join("pkg/package.json"), 2);
        write(&nm.join("pkg/dist/index.js"), 2);
        assert!(find(std::slice::from_ref(&root), &none()).is_empty());
    }

    #[test]
    fn never_enters_renamed_node_modules_copies() {
        let (_t, root) = tmp();
        let p = root.join("proj");
        write(&p.join("package.json"), 2);
        for copy in ["node_modules.heal-backup", "Node_Modules.orphaned-park-41504-abc"] {
            let c = p.join(copy);
            write(&c.join("pkg/package.json"), 2);
            write(&c.join("pkg/node_modules/x/a.js"), 2);
            write(&c.join("pkg/dist/index.js"), 2);
        }
        assert!(find(std::slice::from_ref(&root), &none()).is_empty());
        // A root inside one is not walked either.
        assert!(find(&[p.join("node_modules.heal-backup")], &none()).is_empty());
    }

    #[test]
    fn never_enters_a_conda_install_or_environment() {
        let (_t, root) = tmp();
        // anaconda3 is a tool install: `conda-meta` sits directly inside it.
        let conda = root.join("anaconda3");
        fs::create_dir_all(conda.join("conda-meta")).unwrap();
        write(&conda.join("Lib/json/__init__.py"), 2);
        write(&conda.join("Lib/json/__pycache__/x.pyc"), 2);
        write(&conda.join("pkg/package.json"), 2);
        write(&conda.join("pkg/node_modules/a.js"), 2);
        // An environment under it, reached as its own root, too.
        let env = conda.join("envs").join("py311");
        fs::create_dir_all(env.join("conda-meta")).unwrap();
        write(&env.join("Lib/os.py"), 2);
        write(&env.join("Lib/__pycache__/os.pyc"), 2);
        // A real project beside it is still found.
        let p = root.join("proj");
        write(&p.join("app.py"), 2);
        write(&p.join("__pycache__/app.pyc"), 2);
        // A `conda-meta` deeper down doesn't hide the folder above it.
        let q = root.join("q");
        write(&q.join("app.py"), 2);
        write(&q.join("__pycache__/app.pyc"), 2);
        fs::create_dir_all(q.join("sub").join("conda-meta")).unwrap();
        assert_eq!(
            find(std::slice::from_ref(&root), &none()),
            vec![p.join("__pycache__"), q.join("__pycache__")]
        );
        assert!(find(std::slice::from_ref(&env), &none()).is_empty(), "a root that is a conda env");
        assert!(find(&[env.join("Lib")], &none()).is_empty(), "a root inside a conda env");
    }

    #[test]
    fn skips_tool_areas_in_any_profile() {
        let (_t, root) = tmp();
        // root plays C:\Users; "alice" and "bob" are profiles.
        for p in ["alice/.vscode/extensions/x", "bob/AppData/Local/Programs/app", "bob/scoop/apps/y"] {
            write(&root.join(p).join("package.json"), 2);
            write(&root.join(p).join("node_modules/a.js"), 2);
        }
        write(&root.join("alice/work/package.json"), 2);
        write(&root.join("alice/work/node_modules/a.js"), 2);
        let skip = SkipSet::new(Vec::<PathBuf>::new(), &[], Some(root.clone()));
        assert_eq!(
            find(std::slice::from_ref(&root), &skip),
            vec![root.join("alice").join("work").join("node_modules")]
        );
        // A root that is itself inside a tool area is not walked.
        assert!(find(&[root.join("alice/.vscode")], &skip).is_empty());
    }

    #[test]
    fn does_not_follow_junctions() {
        let (_t, base) = tmp();
        let outside = base.join("outside");
        write(&outside.join("package.json"), 2);
        write(&outside.join("node_modules/a.js"), 2);
        let root = base.join("root");
        fs::create_dir(&root).unwrap();
        junction(&root.join("link"), &outside);
        assert!(find(&[root], &none()).is_empty());
    }

    #[test]
    fn root_that_is_or_sits_under_a_junction_is_not_walked() {
        let (_t, base) = tmp();
        let outside = base.join("outside");
        write(&outside.join("proj/package.json"), 2);
        write(&outside.join("proj/node_modules/a.js"), 2);
        let link = base.join("link");
        junction(&link, &outside);
        assert!(find(std::slice::from_ref(&link), &none()).is_empty());
        assert!(find(&[link.join("proj")], &none()).is_empty());
        assert!(outside.join("proj/node_modules/a.js").is_file());
        // The real folder is still found when given directly.
        assert_eq!(find(std::slice::from_ref(&outside), &none()), vec![outside.join("proj").join("node_modules")]);
    }

    #[test]
    fn blank_path_exclusions_are_ignored() {
        let (_t, root) = tmp();
        for blank in ["", "   "] {
            let skip = SkipSet::standard(&[blank.to_string()], &[]);
            assert!(!skip.skips_path(&root), "{blank:?}");
            assert!(!skip.skips_path(Path::new(r"\\srv\share\code")), "{blank:?}");
        }
    }

    #[test]
    fn path_exclusions_are_trimmed() {
        let (_t, root) = tmp();
        let padded = format!("  {}	 ", root.join("a").display());
        let skip = SkipSet::standard(&[padded], &[]);
        assert!(skip.skips_path(&root.join("a").join("x")));
        assert!(!skip.skips_path(&root.join("b")));
    }

    #[test]
    fn name_exclusion_matches_any_component() {
        let skip = SkipSet::new(Vec::<PathBuf>::new(), &["keep".to_string()], None);
        assert!(skip.skips_any_name(Path::new(r"C:\code\Keep\p\node_modules")));
        assert!(skip.skips_any_name(Path::new(r"C:\code\p\keep")));
        assert!(!skip.skips_any_name(Path::new(r"C:\code\keeper\p\node_modules")));
    }

    #[test]
    fn path_and_name_exclusions() {
        let (_t, root) = tmp();
        for p in ["a", "b"] {
            write(&root.join(p).join("Cargo.toml"), 2);
            write(&root.join(p).join("target/x"), 2);
        }
        let skip = SkipSet::new(vec![root.join("a")], &[], None);
        assert_eq!(find(std::slice::from_ref(&root), &skip), vec![root.join("b").join("target")]);
        let skip = SkipSet::new(Vec::<PathBuf>::new(), &["TARGET".to_string()], None);
        assert!(find(std::slice::from_ref(&root), &skip).is_empty());
    }

    #[test]
    fn exclusion_written_differently_still_matches() {
        let (_t, root) = tmp();
        write(&root.join("a/Cargo.toml"), 2);
        write(&root.join("a/target/x"), 2);
        let odd = PathBuf::from(root.join("A").to_string_lossy().replace('\\', "/").to_uppercase());
        let skip = SkipSet::new(vec![odd], &[], None);
        assert!(find(std::slice::from_ref(&root), &skip).is_empty());
    }

    #[test]
    fn case_insensitive_and_python() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/Node_Modules/a"), 2);
        write(&root.join("py/app.py"), 2);
        write(&root.join("py/__pycache__/app.pyc"), 2);
        assert_eq!(
            find(std::slice::from_ref(&root), &none()),
            vec![root.join("p").join("Node_Modules"), root.join("py").join("__pycache__")]
        );
    }

    #[test]
    fn marker_must_be_a_file_not_a_folder() {
        let (_t, root) = tmp();
        let p = root.join("proj");
        fs::create_dir_all(p.join("package.json")).unwrap();
        write(&p.join("node_modules/a.js"), 2);
        assert!(find(std::slice::from_ref(&root), &none()).is_empty());
    }

    #[test]
    fn user_only_keeps_user_exclusions_but_no_protected_areas() {
        let (_t, root) = tmp();
        let skip = SkipSet::user_only(
            &[format!(" {} ", root.join("a").display()), "  ".into()],
            &["keep".into()],
        );
        assert!(skip.skips_path(&root.join("a").join("x")));
        assert!(!skip.skips_path(&root.join("b")));
        assert!(skip.skips_any_name(&root.join("keep").join("x")));
        assert!(!skip.skips_path(Path::new(r"\\srv\share\code")), "blank entry ignored");
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let npm = norm(Path::new(&local)).join("npm-cache");
            assert!(SkipSet::standard(&[], &[]).skips_path(&npm), "setup: protected for projects");
            assert!(!skip.skips_path(&npm), "not protected for caches");
        }
    }
}
