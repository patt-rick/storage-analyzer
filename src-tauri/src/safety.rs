//! Every eligibility check for a project candidate. Called at scan time and
//! again immediately before deleting.

use std::fs;
use std::path::{Path, PathBuf};

use crate::git::{self, GitBadge, GitCache};
use crate::platform;
use crate::rules;
use crate::sources::project::{norm, SkipSet};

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
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return no("Not a project folder", GitBadge::Unknown);
    };
    let name = name.to_string_lossy();

    // 1. Rule + marker beside it.
    let Some(rule) = rules::rule_for(&name) else {
        return no("No longer matches a rule", GitBadge::Unknown);
    };
    let siblings: Vec<String> = match fs::read_dir(parent) {
        Ok(rd) => rd
            .filter_map(Result::ok)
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
    //    and never inside a folder the walker would not enter.
    if skip.skips_path(&norm(path)) || skip.skips_name(&name) {
        return no("Excluded or protected location", GitBadge::Unknown);
    }
    let inside_never_descend = parent
        .components()
        .any(|c| rules::never_descend(&c.as_os_str().to_string_lossy()));
    if inside_never_descend {
        return no("Inside a dependency or tool folder", GitBadge::Unknown);
    }

    // 4a. A repository inside the candidate (worktree, nested clone) holds
    //     work git can't see from the parent: never eligible. `size.rs` also
    //     looks for `.git` at every depth.
    if fs::symlink_metadata(path.join(".git")).is_ok() {
        return no("Contains a git repository", GitBadge::Unknown);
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
    let eligible = match git::tracks_anything(parent, &name) {
        Ok(false) => Ok(()),
        Ok(true) => Err("Git tracks files in this folder".to_string()),
        Err(e) => Err(format!("Git check failed: {e}")),
    };
    Assessment { eligible, badge: info.badge, last_commit: info.last_commit }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{commit_all, git_repo, junction, write};
    use std::fs;

    fn none() -> SkipSet {
        SkipSet::new(Vec::<PathBuf>::new(), &[], None)
    }

    #[test]
    fn no_git_node_modules_is_eligible() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("p/package.json"), 2);
        write(&t.path().join("p/node_modules/a.js"), 2);
        let a = assess(&t.path().join("p/node_modules"), &none(), &GitCache::default());
        assert_eq!(a.eligible, Ok(()));
        assert_eq!(a.badge, GitBadge::NoGit);
    }

    #[test]
    fn vanished_marker_is_not_eligible() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("p/node_modules/a.js"), 2);
        let a = assess(&t.path().join("p/node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.is_err());
    }

    #[test]
    fn under_a_junction_is_not_eligible() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("real");
        write(&real.join("package.json"), 2);
        write(&real.join("node_modules/a.js"), 2);
        let link = t.path().join("link");
        junction(&link, &real);
        let a = assess(&link.join("node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.unwrap_err().contains("link"));
    }

    #[test]
    fn tracked_folder_is_not_eligible() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("r");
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
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("r");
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
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join(".git"), "garbage").unwrap();
        write(&t.path().join("package.json"), 2);
        write(&t.path().join("node_modules/a.js"), 2);
        let a = assess(&t.path().join("node_modules"), &none(), &GitCache::default());
        assert!(a.eligible.is_err());
        assert_eq!(a.badge, GitBadge::Unknown);
    }

    #[test]
    fn excluded_path_is_not_eligible() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("p/package.json"), 2);
        write(&t.path().join("p/node_modules/a.js"), 2);
        let skip = SkipSet::new(vec![t.path().join("p")], &[], None);
        let a = assess(&t.path().join("p/node_modules"), &skip, &GitCache::default());
        assert!(a.eligible.is_err());
    }

    #[test]
    fn repo_inside_candidate_is_not_eligible() {
        // e.g. a gh-pages deploy clone in dist/ with unpushed commits.
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("r");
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
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("r");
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
        let t = tempfile::tempdir().unwrap();
        let outer = t.path().join("outer");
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
}
