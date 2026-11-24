//! Project-folder walker: finds rule folders with a marker beside them and
//! never descends into them, into links, or into protected/tool areas.

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use rayon::prelude::*;

use crate::exclude::Excluder;
use crate::platform::{self, ATTR_DIRECTORY, ATTR_REPARSE_POINT};
use crate::rules;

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

/// For each path, does it lie strictly inside another path of the list?
/// Compared on whole components, case-insensitively (callers pass
/// normalized paths). Overlapping roots (one inside a `target`) can report a
/// folder inside another candidate; deleting both would overlap.
pub fn nested_in_another(paths: &[PathBuf]) -> Vec<bool> {
    let keys: Vec<String> = paths.iter().map(|p| key(p)).collect();
    let mut order: Vec<usize> = (0..keys.len()).collect();
    order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
    // Sorted, everything under a key follows it in one run: compare each
    // key with the last one kept.
    let mut nested = vec![false; paths.len()];
    let mut kept: Option<&str> = None;
    for i in order {
        let k = keys[i].as_str();
        match kept {
            Some(top) if k.starts_with(top) && k != top => nested[i] = true,
            _ => kept = Some(k),
        }
    }
    nested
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
    #[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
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
        if skip.skips_path(&r) || inside_never_descend || platform::is_reparse(&r).unwrap_or(true) {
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
        let nested = nested_in_another(&all);
        assert_eq!(nested, vec![false, true, false, false, true]);
        assert!(nested_in_another(&[]).is_empty());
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
