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
}

pub fn assess(path: &Path, skip: &SkipSet, git_cache: &GitCache) -> Assessment {
    let no = |reason: &str, badge| Assessment {
        eligible: Err(reason.to_string()),
        badge,
        last_commit: None,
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
    for a in path.ancestors() {
        if a.parent().is_none() {
            break; // drive root
        }
        match platform::is_reparse(a) {
            Ok(false) => {}
            Ok(true) => return no("Inside a link or cloud folder", GitBadge::Unknown),
            Err(_) => return no("Path can't be read", GitBadge::Unknown),
        }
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
    let mut inside_never_descend = false;
    for c in norm_parent.components() {
        let c = c.as_os_str().to_string_lossy();
        // A name exclusion added after the scan still covers everything below it.
        if skip.skips_name(&c) {
            return no("Excluded or protected location", GitBadge::Unknown);
        }
        inside_never_descend |= rules::never_descend(&c);
    }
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
    let top: Option<PathBuf> = match git::toplevel(parent) {
        Ok(t) => t,
        Err(e) => return no(&format!("Git check failed: {e}"), GitBadge::Unknown),
    };
    let Some(top) = top else {
        return Assessment { eligible: Ok(()), badge: GitBadge::NoGit, last_commit: None };
    };
    let info = git_cache.repo_info(&top);
    let eligible = match git::tracks_anything(&top, path) {
        Ok(false) => Ok(()),
        Ok(true) => Err("Git tracks files in this folder".to_string()),
        Err(e) => Err(format!("Git check failed: {e}")),
    };
    Assessment { eligible, badge: info.badge, last_commit: info.last_commit }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{commit_all, git_repo, junction, short_path, tmp, write};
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

    /// Adds a deny ACE for Everyone on `path`; removed again on drop (even on
    /// panic) so the temp folder can be cleaned up.
    struct Deny(PathBuf);
    impl Deny {
        fn new(path: &Path, rights: &str) -> Self {
            let ok = std::process::Command::new("icacls")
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
            let out = std::process::Command::new("icacls")
                .arg(&self.0)
                .arg("/remove:d")
                .arg("*S-1-1-0")
                .output();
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
            eprintln!("note: this volume makes no 8.3 short names; nothing to check");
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
            eprintln!("note: this volume makes no 8.3 short names; nothing to check");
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
}
