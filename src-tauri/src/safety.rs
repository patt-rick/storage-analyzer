//! Every eligibility check for a project candidate. Called at scan time and
//! again immediately before deleting.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::git::{self, GitBadge, GitCache};
use crate::platform;
use crate::rules;
use crate::sources::project::{try_norm, SkipSet};

pub struct Assessment {
    /// `Err(reason)` when the candidate must not be deleted.
    pub eligible: Result<(), String>,
    pub badge: GitBadge,
    pub last_commit: Option<i64>,
    /// Why the git state is unknown, when that's known (current branch has no commits yet).
    pub unknown_reason: Option<String>,
}

pub fn assess(path: &Path, skip: &SkipSet, git_cache: &GitCache) -> Assessment {
    let no = |reason: &str, badge| Assessment {
        eligible: Err(reason.to_string()),
        badge,
        last_commit: None,
        unknown_reason: None,
    };
    // Absolute and plain: `.`/`..` would let the textual checks below judge
    // a different folder than the one deleted.
    let plain = path
        .components()
        .all(|c| !matches!(c, Component::CurDir | Component::ParentDir));
    if !path.is_absolute() || !plain {
        return no("Not a project folder", GitBadge::Unknown);
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return no("Not a project folder", GitBadge::Unknown);
    };
    let name = name.to_string_lossy();

    // 1. Rule + marker beside it. Files only, like the walker: a folder named
    //    `package.json` is no marker (`DirEntry::file_type` doesn't follow links).
    let Some(rule) = rules::rule_for(&name) else {
        return no("No longer matches a rule", GitBadge::Unknown);
    };
    let siblings: Vec<String> = match fs::read_dir(parent) {
        Ok(rd) => rd
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => return no("Project folder can't be read", GitBadge::Unknown),
    };
    if !rule.marker_present(siblings.iter().map(String::as_str)) {
        return no("Project marker file is missing", GitBadge::Unknown);
    }

    // 2. No link anywhere on the path.
    if let Err(reason) = no_links_on_path(path) {
        return no(reason, GitBadge::Unknown);
    }

    // 3. Exclusions, protected and tool areas (judged on the normalized path),
    //    and never inside a folder the walker would not enter. A path that
    //    can't be normalized is refused, never judged in its raw form.
    let Ok(normalized) = try_norm(path) else {
        return no("Path can't be read", GitBadge::Unknown);
    };
    if skip.skips_path(&normalized) || skip.skips_name(&name) {
        return no("Excluded or protected location", GitBadge::Unknown);
    }
    // Parents come from the normalized path too: a raw 8.3 name (`NODE_M~1`)
    // would match no name rule.
    let Some(norm_parent) = normalized.parent() else {
        return no("Not a project folder", GitBadge::Unknown);
    };
    // A name exclusion added after the scan still covers everything below it.
    if skip.skips_any_name(norm_parent) {
        return no("Excluded or protected location", GitBadge::Unknown);
    }
    let inside_never_descend = norm_parent
        .components()
        .any(|c| rules::never_descend(&c.as_os_str().to_string_lossy()));
    if inside_never_descend {
        return no("Inside a dependency or tool folder", GitBadge::Unknown);
    }

    // 4a. A repository inside the candidate (worktree, nested clone) holds
    //     work git can't see from the parent: never eligible. `size.rs` also
    //     looks for `.git` at every depth. Only "not found" counts as absent.
    match fs::symlink_metadata(path.join(".git")) {
        Ok(_) => return no("Contains a git repository", GitBadge::Unknown),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return no("Path can't be read", GitBadge::Unknown),
    }

    // 4b. Git: nothing tracked inside, judged by the innermost repo.
    // The normalized parent: the folder judged above, not its raw spelling.
    let top: Option<PathBuf> = match git::toplevel(norm_parent) {
        Ok(t) => t,
        Err(e) => return no(&format!("Git check failed: {e}"), GitBadge::Unknown),
    };
    let Some(top) = top else {
        return Assessment { eligible: Ok(()), badge: GitBadge::NoGit, last_commit: None, unknown_reason: None };
    };
    let info = git_cache.repo_info(&top);
    let eligible = match git::tracks_anything(&top, path) {
        Ok(false) => Ok(()),
        Ok(true) => Err("Git tracks files in this folder".to_string()),
        Err(e) => Err(format!("Git check failed: {e}")),
    };
    let unknown_reason = info.no_commits.then(|| {
        let top = top.to_string_lossy().replace('/', "\\");
        format!("Current branch has no commits yet: {top}")
    });
    Assessment { eligible, badge: info.badge, last_commit: info.last_commit, unknown_reason }
}

/// `Ok` when neither `path` nor any ancestor below the drive root is a link
/// (junction, symlink, mount point, cloud placeholder). Never follows links;
/// a component that can't be read counts as a refusal.
pub fn no_links_on_path(path: &Path) -> Result<(), &'static str> {
    for a in path.ancestors() {
        if a.parent().is_none() {
            break; // drive root
        }
        match platform::is_reparse(a) {
            Ok(false) => {}
            Ok(true) => return Err("Inside a link or cloud folder"),
            Err(_) => return Err("Path can't be read"),
        }
    }
    Ok(())
}

/// The folder at `path` is still the one scanned: present, not itself a link,
/// the same canonical path as at scan time (`canonical`), and no link on any
/// ancestor. Never follows links.
#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
pub fn still_same_folder(path: &Path, canonical: &str) -> Result<(), &'static str> {
    match platform::is_reparse(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("No longer exists"),
        Err(_) => return Err("Path can't be read"),
        Ok(true) => return Err("Moved or replaced since the scan"),
        Ok(false) => {}
    }
    let canon = fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    if canon.is_empty() || canon != canonical {
        return Err("Moved or replaced since the scan");
    }
    no_links_on_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{commit_all, git_repo, junction, short_path, tmp, write, Deny};
    use std::fs;

    fn none() -> SkipSet {
        SkipSet::new(Vec::<PathBuf>::new(), &[], None)
    }

    #[test]
    fn no_git_node_modules_is_eligible() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/a.js"), 2);
        let a = assess(&root.join("p/node_modules"), &none(), &GitCache::default());
        assert_eq!(a.eligible, Ok(()));
        assert_eq!(a.badge, GitBadge::NoGit);
    }

    #[test]
    fn inside_renamed_node_modules_copy_is_not_eligible() {
        let (_t, root) = tmp();
        let pkg = root.join("p/node_modules.heal-backup/pkg");
        write(&pkg.join("package.json"), 2);
        write(&pkg.join("node_modules/a.js"), 2);
        write(&pkg.join("dist/a.js"), 2);
        for c in ["node_modules", "dist"] {
            let a = assess(&pkg.join(c), &none(), &GitCache::default());
            assert!(a.eligible.unwrap_err().contains("dependency"), "{c}");
        }
    }

    #[test]
    fn vanished_marker_is_not_eligible() {
        let (_t, root) = tmp();
        write(&root.join("p/node_modules/a.js"), 2);
        let a = assess(&root.join("p/node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.is_err());
    }

    #[test]
    fn under_a_junction_is_not_eligible() {
        let (_t, root) = tmp();
        let real = root.join("real");
        write(&real.join("package.json"), 2);
        write(&real.join("node_modules/a.js"), 2);
        let link = root.join("link");
        junction(&link, &real);
        let a = assess(&link.join("node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("link"));
    }

    #[test]
    fn no_links_on_path_finds_junction_ancestor() {
        let (_t, root) = tmp();
        let real = root.join("real");
        write(&real.join("node_modules/a.js"), 2);
        assert_eq!(no_links_on_path(&real.join("node_modules")), Ok(()));
        let link = root.join("link");
        junction(&link, &real);
        assert_eq!(no_links_on_path(&link.join("node_modules")), Err("Inside a link or cloud folder"));
        assert_eq!(no_links_on_path(&link), Err("Inside a link or cloud folder"));
        assert_eq!(no_links_on_path(&root.join("missing/x")), Err("Path can't be read"));
    }

    #[test]
    fn tracked_folder_is_not_eligible() {
        let (_t, root) = tmp();
        let r = root.join("r");
        git_repo(&r);
        write(&r.join("package.json"), 2);
        write(&r.join("dist/app.js"), 2);
        commit_all(&r);
        let a = assess(&r.join("dist"), &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("tracks"));
        assert_eq!(a.badge, GitBadge::Clean);
    }

    #[test]
    fn ignored_folder_in_clean_repo_is_eligible() {
        let (_t, root) = tmp();
        let r = root.join("r");
        git_repo(&r);
        write(&r.join("package.json"), 2);
        fs::write(r.join(".gitignore"), "node_modules/\n").unwrap();
        commit_all(&r);
        write(&r.join("node_modules/a.js"), 2);
        let a = assess(&r.join("node_modules"), &none(), &GitCache::default());
        assert_eq!(a.eligible, Ok(()));
        assert_eq!(a.badge, GitBadge::Clean);
        assert!(a.last_commit.is_some());
    }

    #[test]
    fn git_error_is_not_eligible() {
        let (_t, root) = tmp();
        fs::write(root.join(".git"), "garbage").unwrap();
        write(&root.join("package.json"), 2);
        write(&root.join("node_modules/a.js"), 2);
        let a = assess(&root.join("node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.is_err());
        assert_eq!(a.badge, GitBadge::Unknown);
    }

    #[test]
    fn repo_pointing_git_at_a_network_path_is_not_eligible() {
        let (_t, root) = tmp();
        let r = root.join("r");
        git_repo(&r);
        write(&r.join("package.json"), 2);
        fs::write(r.join(".gitignore"), "node_modules/\n").unwrap();
        commit_all(&r);
        write(&r.join("node_modules/a.js"), 2);
        crate::testutil::git(&r, &["config", "core.excludesFile", r"\\localhost\sweep-no-such-share\x"]);
        let a = assess(&r.join("node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("network"));
        assert_eq!(a.badge, GitBadge::Unknown);
    }

    #[test]
    fn excluded_path_is_not_eligible() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/a.js"), 2);
        let skip = SkipSet::new(vec![root.join("p")], &[], None);
        let a = assess(&root.join("p/node_modules"), &skip, &GitCache::default());
        assert!(a.eligible.is_err());
    }

    #[test]
    fn repo_inside_candidate_is_not_eligible() {
        // e.g. a gh-pages deploy clone in dist/ with unpushed commits.
        let (_t, root) = tmp();
        let r = root.join("r");
        git_repo(&r);
        write(&r.join("package.json"), 2);
        fs::write(r.join(".gitignore"), "dist/\n").unwrap();
        commit_all(&r);
        let d = r.join("dist");
        git_repo(&d);
        write(&d.join("index.html"), 2);
        commit_all(&d);
        let a = assess(&d, &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("git repository"));
    }

    #[test]
    fn untracked_unignored_folder_is_eligible() {
        let (_t, root) = tmp();
        let r = root.join("r");
        git_repo(&r);
        write(&r.join("Cargo.toml"), 2);
        commit_all(&r);
        write(&r.join("target/x.o"), 2);
        let a = assess(&r.join("target"), &none(), &GitCache::default());
        assert_eq!(a.eligible, Ok(()));
        assert_eq!(a.badge, GitBadge::Dirty, "untracked target shows as a change");
    }

    #[test]
    fn nested_repo_tracking_is_judged_by_inner_repo() {
        let (_t, root) = tmp();
        let outer = root.join("outer");
        git_repo(&outer);
        fs::write(outer.join(".gitignore"), "inner/\n").unwrap();
        commit_all(&outer);
        let inner = outer.join("inner");
        git_repo(&inner);
        write(&inner.join("package.json"), 2);
        write(&inner.join("dist/app.js"), 2);
        commit_all(&inner);
        let a = assess(&inner.join("dist"), &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("tracks"));
    }

    #[test]
    fn broken_inner_repo_is_not_judged_by_the_outer_repo() {
        // git skips a `.git` it doesn't recognise (no HEAD) and climbs to the
        // outer repo, which ignores `inner/`: that must never read as eligible.
        let (_t, root) = tmp();
        let outer = root.join("outer");
        git_repo(&outer);
        fs::write(outer.join(".gitignore"), "inner/
").unwrap();
        commit_all(&outer);
        let inner = outer.join("inner");
        git_repo(&inner);
        write(&inner.join("package.json"), 2);
        write(&inner.join("dist/app.js"), 2);
        commit_all(&inner);
        fs::remove_file(inner.join(".git/HEAD")).unwrap();
        let a = assess(&inner.join("dist"), &none(), &GitCache::default());
        assert!(a.eligible.is_err(), "judged by the outer repo: {:?}", a.eligible);
        assert_eq!(a.badge, GitBadge::Unknown);
    }

    #[test]
    fn unreadable_git_marker_is_not_eligible() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        let c = root.join("p/node_modules");
        fs::create_dir_all(c.join(".git")).unwrap();
        // Order matters for cleanup: the inner deny is dropped first.
        let _list = Deny::new(&c, "RD");
        let _attrs = Deny::new(&c.join(".git"), "RA");
        let e = fs::symlink_metadata(c.join(".git")).unwrap_err();
        assert_ne!(e.kind(), std::io::ErrorKind::NotFound, "setup: .git must be unreadable");
        let a = assess(&c, &none(), &GitCache::default());
        assert!(a.eligible.is_err(), "an unreadable .git must not count as absent");
    }

    #[test]
    fn name_exclusion_on_a_parent_folder_is_not_eligible() {
        let (_t, root) = tmp();
        write(&root.join("keep/p/package.json"), 2);
        write(&root.join("keep/p/node_modules/a.js"), 2);
        let skip = SkipSet::new(Vec::<PathBuf>::new(), &["KEEP".to_string()], None);
        let a = assess(&root.join("keep/p/node_modules"), &skip, &GitCache::default());
        assert!(a.eligible.is_err());
    }

    #[test]
    fn marker_that_is_a_folder_does_not_count() {
        let (_t, root) = tmp();
        fs::create_dir_all(root.join("p/package.json")).unwrap();
        write(&root.join("p/node_modules/a.js"), 2);
        let a = assess(&root.join("p/node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("marker"));
    }

    #[test]
    fn path_with_parent_components_is_not_eligible() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/x/a.txt"), 2);
        write(&root.join("p/node_modules/a.js"), 2);
        let a = assess(&root.join(r"p\x\..\node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.is_err());
    }

    #[test]
    fn relative_path_is_not_eligible() {
        let a = assess(Path::new(r"p\node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.is_err());
    }

    #[test]
    fn missing_candidate_is_not_eligible() {
        // canonicalize fails: never fall back to the raw path.
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        let a = assess(&root.join("p/node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.is_err());
    }

    #[test]
    fn case_only_rename_of_an_ancestor_is_not_eligible() {
        let (_t, root) = tmp();
        let r = root.join("r");
        git_repo(&r);
        write(&r.join("Web/package.json"), 2);
        write(&r.join("Web/dist/app.js"), 2);
        commit_all(&r);
        fs::rename(r.join("Web"), r.join("tmp-rename")).unwrap();
        fs::rename(r.join("tmp-rename"), r.join("web")).unwrap();
        let a = assess(&r.join("web/dist"), &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("tracks"));
    }

    #[test]
    fn short_name_of_a_dependency_folder_parent_is_not_eligible() {
        // `...\NODE_M~1\pkg\dist`: the raw parent names no `node_modules`.
        let (_t, root) = tmp();
        let pkg = root.join("node_modules/pkg");
        write(&pkg.join("package.json"), 2);
        write(&pkg.join("dist/a.js"), 2);
        let nm = short_path(&root.join("node_modules"));
        if nm == root.join("node_modules") {
            eprintln!("SKIPPED: no 8.3 short names on this volume ({}); this check did not run", root.display());
            return;
        }
        let a = assess(&nm.join("pkg").join("dist"), &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("dependency"));
    }

    #[test]
    fn short_name_of_a_name_excluded_parent_is_not_eligible() {
        let (_t, root) = tmp();
        write(&root.join("keepthisone/p/package.json"), 2);
        write(&root.join("keepthisone/p/node_modules/a.js"), 2);
        let keep = short_path(&root.join("keepthisone"));
        if keep == root.join("keepthisone") {
            eprintln!("SKIPPED: no 8.3 short names on this volume ({}); this check did not run", root.display());
            return;
        }
        let skip = SkipSet::new(Vec::<PathBuf>::new(), &["keepthisone".to_string()], None);
        let a = assess(&keep.join("p").join("node_modules"), &skip, &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("Excluded"));
    }

    #[test]
    fn case_only_rename_of_a_non_ascii_ancestor_is_not_eligible() {
        let (_t, root) = tmp();
        let r = root.join("r");
        git_repo(&r);
        write(&r.join("Über/package.json"), 2);
        write(&r.join("Über/dist/app.js"), 2);
        commit_all(&r);
        fs::rename(r.join("Über"), r.join("tmp-rename")).unwrap();
        fs::rename(r.join("tmp-rename"), r.join("über")).unwrap();
        let a = assess(&r.join("über/dist"), &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("tracks"));
    }

    #[test]
    fn still_same_folder_checks_presence_links_and_canonical() {
        let (_t, root) = tmp();
        let d = root.join("d");
        fs::create_dir_all(&d).unwrap();
        let canon = fs::canonicalize(&d).unwrap().to_string_lossy().into_owned();
        assert_eq!(still_same_folder(&d, &canon), Ok(()));
        assert_eq!(still_same_folder(&d, "elsewhere"), Err("Moved or replaced since the scan"));
        let other = root.join("other");
        fs::create_dir_all(&other).unwrap();
        fs::remove_dir(&d).unwrap();
        assert_eq!(still_same_folder(&d, &canon), Err("No longer exists"));
        junction(&d, &other);
        assert_eq!(still_same_folder(&d, &canon), Err("Moved or replaced since the scan"));
    }
}
