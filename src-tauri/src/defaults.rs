//! Which candidates start ticked, and how "last touched" is measured.

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::git::GitBadge;
use crate::model::{Candidate, CandidateKind};
use crate::sources::caches;

const DAY: i64 = 86_400;
/// `tick_decision`'s reason for an unknown git state (made specific, when
/// it can be, by `sources::project::build_candidate`).
pub const GIT_UNKNOWN: &str = "Git state unknown";
/// Without git we only pre-tick folders that are always regenerated.
const NO_GIT_PRETICK: &[&str] = &["node_modules", "target", ".next", "__pycache__", ".gradle"];

/// Later of the last commit and the newest file directly in `project`.
pub fn last_touched(project: &Path, last_commit: Option<i64>) -> Option<i64> {
    let newest_file = fs::read_dir(project).ok().and_then(|rd| {
        rd.filter_map(Result::ok)
            .filter_map(|e| e.metadata().ok())
            .filter(|m| m.is_file())
            .filter_map(|m| m.modified().ok())
            .filter_map(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .max()
    });
    match (newest_file, last_commit) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// `Ok(())` = start ticked; `Err(reason)` = why not (for eligible items).
pub fn tick_decision(c: &Candidate, now: i64, age_days: u32) -> Result<(), String> {
    if !c.eligible {
        return Err(c.reason.clone().unwrap_or_else(|| "Not eligible".into()));
    }
    if c.kind == CandidateKind::Cache {
        return caches::tick_decision(c);
    }
    if c.kind == CandidateKind::Docker {
        return crate::sources::docker::tick_decision(c);
    }
    if c.kind == CandidateKind::Android {
        return crate::sources::android::tick_decision(c);
    }
    let f = c.folder.to_ascii_lowercase();
    if f == ".venv" || f == "venv" {
        return Err("Virtual environments may not rebuild exactly".into());
    }
    match c.badge {
        GitBadge::Dirty => return Err("Project has uncommitted changes".into()),
        GitBadge::Unknown => return Err(GIT_UNKNOWN.into()),
        // Only caches have no badge; a project folder labelled this way has
        // an unknown git state and never starts ticked.
        GitBadge::NotApplicable => return Err(GIT_UNKNOWN.into()),
        GitBadge::NoGit if !NO_GIT_PRETICK.iter().any(|n| n.eq_ignore_ascii_case(&f)) => {
            return Err("Not a git project; check before deleting".into())
        }
        _ => {}
    }
    match c.last_touched {
        None => Err("Last change date unknown".into()),
        Some(t) if now - t < age_days as i64 * DAY => {
            Err(format!("Project touched in the last {age_days} days"))
        }
        Some(_) => Ok(()),
    }
}

/// Sets `pre_ticked` and, for eligible items, `tick_reason` from `tick_decision`.
pub fn apply_tick(c: &mut Candidate, now: i64, age_days: u32) {
    let d = tick_decision(c, now, age_days);
    c.pre_ticked = d.is_ok();
    c.tick_reason = if c.eligible { d.err() } else { None };
}

#[cfg(test)]
pub fn pre_ticked(c: &Candidate, now: i64, age_days: u32) -> bool {
    tick_decision(c, now, age_days).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_800_000_000;

    fn cand(folder: &str, badge: GitBadge, age_days: i64, eligible: bool) -> Candidate {
        Candidate {
            id: folder.into(),
            kind: CandidateKind::ProjectFolder,
            path: folder.into(),
            folder: folder.into(),
            project: "p".into(),
            size: Some(1),
            badge,
            last_touched: Some(NOW - age_days * DAY),
            eligible,
            reason: None,
            note: None,
            pre_ticked: false,
            tick_reason: None,
            canonical: folder.into(),
            docker: None,
        }
    }

    #[test]
    fn reasons_explain_why_not_ticked() {
        let r = |c: &Candidate| tick_decision(c, NOW, 30).unwrap_err();
        assert_eq!(r(&cand("dist", GitBadge::Dirty, 90, true)), "Project has uncommitted changes");
        assert_eq!(r(&cand("dist", GitBadge::Clean, 3, true)), "Project touched in the last 30 days");
        assert_eq!(r(&cand("dist", GitBadge::NoGit, 90, true)), "Not a git project; check before deleting");
        assert_eq!(r(&cand(".venv", GitBadge::Clean, 90, true)), "Virtual environments may not rebuild exactly");
    }

    #[test]
    fn clean_repo_older_than_threshold_is_ticked() {
        assert!(pre_ticked(&cand("dist", GitBadge::Clean, 31, true), NOW, 30));
        assert!(!pre_ticked(&cand("dist", GitBadge::Clean, 29, true), NOW, 30));
    }

    #[test]
    fn dirty_unknown_and_ineligible_never_ticked() {
        assert!(!pre_ticked(&cand("node_modules", GitBadge::Dirty, 90, true), NOW, 30));
        assert!(!pre_ticked(&cand("node_modules", GitBadge::Unknown, 90, true), NOW, 30));
        assert!(!pre_ticked(&cand("node_modules", GitBadge::Clean, 90, false), NOW, 30));
    }

    #[test]
    fn no_git_only_safe_folders() {
        assert!(pre_ticked(&cand("node_modules", GitBadge::NoGit, 90, true), NOW, 30));
        assert!(pre_ticked(&cand("target", GitBadge::NoGit, 90, true), NOW, 30));
        assert!(!pre_ticked(&cand("dist", GitBadge::NoGit, 90, true), NOW, 30));
        assert!(!pre_ticked(&cand("build", GitBadge::NoGit, 90, true), NOW, 30));
    }

    #[test]
    fn project_folder_without_a_badge_is_never_ticked() {
        let r = tick_decision(&cand("node_modules", GitBadge::NotApplicable, 90, true), NOW, 30);
        assert_eq!(r, Err(GIT_UNKNOWN.into()));
    }

    #[test]
    fn venvs_never_ticked() {
        assert!(!pre_ticked(&cand(".venv", GitBadge::Clean, 90, true), NOW, 30));
        assert!(!pre_ticked(&cand("venv", GitBadge::NoGit, 90, true), NOW, 30));
    }

    #[test]
    fn unknown_last_touched_not_ticked() {
        let mut c = cand("target", GitBadge::Clean, 90, true);
        c.last_touched = None;
        assert!(!pre_ticked(&c, NOW, 30));
    }

    #[test]
    fn last_touched_takes_newest_of_commit_and_files() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("a.txt"), "x").unwrap();
        let files = last_touched(t.path(), None).unwrap();
        assert!(files > 1_700_000_000);
        assert_eq!(last_touched(t.path(), Some(files + 100)), Some(files + 100));
        assert_eq!(last_touched(t.path(), Some(1)), Some(files));
    }

    #[test]
    fn docker_ticks_follow_the_spec() {
        use crate::sources::docker::{BUILD_CACHE_ID, CONTAINER_PREFIX, DANGLING_ID, UNUSED_ID};
        let row = |id: &str, size: u64| Candidate {
            id: id.into(),
            kind: CandidateKind::Docker,
            size: Some(size),
            last_touched: None,
            ..cand("x", GitBadge::NotApplicable, 0, true)
        };
        assert!(pre_ticked(&row(DANGLING_ID, 1), NOW, 30));
        assert!(pre_ticked(&row(BUILD_CACHE_ID, 1), NOW, 30));
        assert!(!pre_ticked(&row(BUILD_CACHE_ID, 0), NOW, 30), "nothing to free");
        assert!(!pre_ticked(&row(UNUSED_ID, 1 << 40), NOW, 30), "never");
        assert!(!pre_ticked(&row(&format!("{CONTAINER_PREFIX}abc"), 1 << 40), NOW, 30), "never");
        assert!(!pre_ticked(&row("docker:other", 1), NOW, 30));
    }
}
