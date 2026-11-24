//! Scan pipeline: walk → assess each candidate → size them all. Reports through
//! a `ScanSink` so the Tauri layer can stream events and tests can collect.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use rayon::prelude::*;

use crate::defaults;
use crate::git::GitCache;
use crate::model::{now_secs, Candidate, CandidateKind, ScanResult};
use crate::safety;
use crate::size::{self, Seen};
use crate::sources::project::{find_candidates, nested_in_another, Found, SkipSet, WalkStats};

pub const PNPM_NOTE: &str =
    "Shared with the pnpm store: deleting it may free little while the store remains";

pub trait ScanSink: Sync {
    fn found(&self, c: &Candidate);
    fn sized(&self, id: &str, size: u64, note: Option<&str>);
}

pub struct ScanInput {
    pub scan_id: String,
    pub roots: Vec<PathBuf>,
    pub skip: SkipSet,
    pub age_days: u32,
    pub now: i64,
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
    };
    set_tick(&mut c, now, age_days);
    if c.tick_reason.as_deref() == Some(defaults::GIT_UNKNOWN) {
        if let Some(why) = unknown_reason {
            c.tick_reason = Some(why);
        }
    }
    c
}

fn set_tick(c: &mut Candidate, now: i64, age_days: u32) {
    let d = defaults::tick_decision(c, now, age_days);
    c.pre_ticked = d.is_ok();
    c.tick_reason = if c.eligible { d.err() } else { None };
}

/// Mark a candidate never-deletable after sizing, keeping an earlier reason.
fn refuse(c: &mut Candidate, reason: &str, now: i64, age_days: u32) {
    if c.eligible {
        c.eligible = false;
        c.reason = Some(reason.to_string());
    }
    set_tick(c, now, age_days);
}

pub fn run_scan(input: &ScanInput, cancel: &AtomicBool, sink: &dyn ScanSink) -> ScanResult {
    let git = GitCache::default();
    let stats = WalkStats::default();
    let found = Mutex::new(Vec::new());
    // Overlapping roots (`C:` and `C:`) reach the same folder twice:
    // the first one wins, before any event goes out.
    let ids = Mutex::new(HashSet::new());
    find_candidates(&input.roots, &input.skip, cancel, &stats, &|f: Found| {
        if !ids.lock().unwrap().insert(f.path.to_string_lossy().into_owned()) {
            return;
        }
        let c = build_candidate(&f.path, &input.skip, &git, input.now, input.age_days);
        sink.found(&c);
        found.lock().unwrap().push(c);
    });
    let mut cands = found.into_inner().unwrap();
    // A root inside a candidate (`C:\p` and `C:\p\target\sub`) reports
    // folders the outer candidate already covers: keep only the outer one.
    // The UI drops the others at the `scan-done` reload.
    let paths: Vec<PathBuf> = cands.iter().map(|c| PathBuf::from(&c.path)).collect();
    let mut nested = nested_in_another(&paths).into_iter();
    cands.retain(|_| !nested.next().unwrap_or(false));

    let seen = Seen::default();
    cands.par_iter_mut().for_each(|c| {
        match size::size_of(Path::new(&c.path), &seen, cancel) {
            Ok(s) => {
                c.size = Some(s.bytes);
                if s.pnpm {
                    c.note = Some(PNPM_NOTE.to_string());
                }
                // Never deleted: a repository somewhere inside, or a subfolder
                // that can't be listed (one could hide there). The UI picks
                // this up from the final results (`scan-done` → reload).
                if s.has_git {
                    refuse(c, "Contains a git repository", input.now, input.age_days);
                } else if s.unreadable > 0 {
                    refuse(c, "Part of it can't be read", input.now, input.age_days);
                }
                sink.sized(&c.id, s.bytes, c.note.as_deref());
            }
            // Cancelled before the deep checks (repository, unreadable
            // subfolders) ran: left eligible, but never pre-ticked. Clean
            // re-measures before deleting anyway.
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                c.pre_ticked = false;
                if c.eligible {
                    c.tick_reason = Some("Not fully checked (scan cancelled)".to_string());
                }
            }
            // Couldn't be measured, so the deep checks never ran: refused.
            Err(e) => {
                c.note = Some(format!("Could not measure: {e}"));
                refuse(c, "Can't be read", input.now, input.age_days);
            }
        }
    });
    cands.sort_by_key(|c| std::cmp::Reverse(c.size));

    ScanResult {
        scan_id: input.scan_id.clone(),
        started_at: input.now,
        finished_at: Some(now_secs()),
        candidates: cands,
        skipped_dirs: stats.skipped_unreadable.load(Ordering::Relaxed),
        cancelled: cancel.load(Ordering::Relaxed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::GitBadge;
    use crate::testutil::{tmp, write, Deny};

    #[derive(Default)]
    struct VecSink {
        found: Mutex<Vec<String>>,
        sized: Mutex<Vec<(String, u64)>>,
    }
    impl ScanSink for VecSink {
        fn found(&self, c: &Candidate) {
            self.found.lock().unwrap().push(c.id.clone());
        }
        fn sized(&self, id: &str, size: u64, _note: Option<&str>) {
            self.sized.lock().unwrap().push((id.to_string(), size));
        }
    }

    pub fn input(root: &Path) -> ScanInput {
        ScanInput {
            scan_id: "s1".into(),
            roots: vec![root.to_path_buf()],
            skip: SkipSet::new(Vec::<PathBuf>::new(), &[], None),
            age_days: 30,
            now: now_secs(),
        }
    }

    #[test]
    fn finds_assesses_and_sizes() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/a.bin"), 100_000);
        let sink = VecSink::default();
        let r = run_scan(&input(&root), &AtomicBool::new(false), &sink);
        assert_eq!(r.candidates.len(), 1);
        let c = &r.candidates[0];
        assert!(c.eligible);
        assert_eq!(c.badge, GitBadge::NoGit);
        assert!(c.size.unwrap() >= 100_000);
        assert!(!c.pre_ticked, "touched just now");
        assert_eq!(c.tick_reason.as_deref(), Some("Project touched in the last 30 days"));
        assert_eq!(sink.found.lock().unwrap().len(), 1);
        assert_eq!(sink.sized.lock().unwrap().len(), 1);
        assert!(!r.cancelled);
    }

    #[test]
    fn candidate_inside_another_candidate_is_dropped() {
        // A root inside `target`: its own walk finds a folder the outer
        // candidate already covers. Deleting both would overlap.
        let (_t, root) = tmp();
        write(&root.join("p/Cargo.toml"), 2);
        write(&root.join("p/target/x.o"), 2);
        write(&root.join("p/target/sub/package.json"), 2);
        write(&root.join("p/target/sub/node_modules/a.js"), 2);
        let mut i = input(&root);
        i.roots.push(root.join("p/target/sub"));
        let r = run_scan(&i, &AtomicBool::new(false), &VecSink::default());
        let paths: Vec<&str> = r.candidates.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths.len(), 1, "{paths:?}");
        assert!(paths[0].ends_with("target"), "{paths:?}");
    }

    #[test]
    fn deep_repo_makes_candidate_ineligible() {
        let (_t, root) = tmp();
        write(&root.join("p/Cargo.toml"), 2);
        write(&root.join("p/target/deploy/.git/HEAD"), 2);
        let r = run_scan(&input(&root), &AtomicBool::new(false), &VecSink::default());
        let c = &r.candidates[0];
        assert!(!c.eligible);
        assert!(!c.pre_ticked);
        assert_eq!(c.reason.as_deref(), Some("Contains a git repository"));
    }

    #[test]
    fn unreadable_subfolder_makes_candidate_ineligible() {
        // A .git could hide in a subfolder size_of can't list.
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/a.bin"), 10);
        fs::create_dir_all(root.join("p/node_modules/sub/.git")).unwrap();
        let _deny = Deny::new(&root.join("p/node_modules/sub"), "RD");
        let r = run_scan(&input(&root), &AtomicBool::new(false), &VecSink::default());
        let c = &r.candidates[0];
        assert!(!c.eligible);
        assert!(!c.pre_ticked);
        assert_eq!(c.reason.as_deref(), Some("Part of it can't be read"));
    }

    /// An input whose projects all count as old enough to pre-tick.
    fn old_input(root: &Path) -> ScanInput {
        ScanInput { now: now_secs() + 365 * 86_400, ..input(root) }
    }

    #[test]
    fn old_project_is_pre_ticked() {
        // Baseline for the two tests below: the same setup is pre-ticked.
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/a.bin"), 10);
        let r = run_scan(&old_input(&root), &AtomicBool::new(false), &VecSink::default());
        assert!(r.candidates[0].pre_ticked);
    }

    #[test]
    fn project_inside_a_repo_with_no_commits_says_so() {
        // A home folder `git init`ed and never committed to: badge Unknown,
        // never pre-ticked, and the row says why.
        let (_t, root) = tmp();
        crate::testutil::git_repo(&root);
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/a.bin"), 10);
        let r = run_scan(&old_input(&root), &AtomicBool::new(false), &VecSink::default());
        let c = &r.candidates[0];
        assert!(c.eligible, "{:?}", c.reason);
        assert_eq!(c.badge, GitBadge::Unknown);
        assert!(!c.pre_ticked);
        let why = c.tick_reason.as_deref().unwrap_or_default();
        let name = root.file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(why.starts_with("Inside a repository with no commits: "), "{why}");
        assert!(why.to_lowercase().ends_with(&format!("\\{name}")), "{why}");
    }

    #[test]
    fn unmeasurable_candidate_is_refused() {
        // The deep .git / unreadable checks never ran: never deletable.
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/a.bin"), 10);
        let _deny = Deny::new(&root.join("p/node_modules"), "RD");
        let r = run_scan(&old_input(&root), &AtomicBool::new(false), &VecSink::default());
        let c = &r.candidates[0];
        assert!(!c.eligible);
        assert!(!c.pre_ticked);
        assert_eq!(c.reason.as_deref(), Some("Can't be read"));
        assert!(c.note.as_deref().is_some_and(|n| n.starts_with("Could not measure")));
    }

    /// Cancels the scan as soon as the first candidate is found, so sizing
    /// is interrupted.
    struct CancelOnFound<'a>(&'a AtomicBool);
    impl ScanSink for CancelOnFound<'_> {
        fn found(&self, _: &Candidate) {
            self.0.store(true, Ordering::Relaxed);
        }
        fn sized(&self, _: &str, _: u64, _: Option<&str>) {}
    }

    #[test]
    fn candidate_unsized_by_cancel_is_not_pre_ticked() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/a.bin"), 10);
        let cancel = AtomicBool::new(false);
        let r = run_scan(&old_input(&root), &cancel, &CancelOnFound(&cancel));
        assert!(r.cancelled);
        let c = &r.candidates[0];
        assert_eq!(c.size, None, "setup: sizing was interrupted");
        assert!(c.eligible, "eligibility is left as is");
        assert!(!c.pre_ticked);
        assert_eq!(c.tick_reason.as_deref(), Some("Not fully checked (scan cancelled)"));
    }

    #[test]
    fn overlapping_roots_report_each_candidate_once() {
        let (_t, root) = tmp();
        write(&root.join("a/b/p/package.json"), 2);
        write(&root.join("a/b/p/node_modules/x.bin"), 10);
        let sink = VecSink::default();
        let inp = ScanInput {
            roots: vec![root.join("a"), root.join("a/b"), root.join("a")],
            ..input(&root)
        };
        let r = run_scan(&inp, &AtomicBool::new(false), &sink);
        assert_eq!(r.candidates.len(), 1);
        let id = &r.candidates[0].id;
        let found = sink.found.lock().unwrap();
        assert_eq!(found.iter().filter(|f| *f == id).count(), 1, "found once: {found:?}");
        assert_eq!(found.len(), 1);
        let sized = sink.sized.lock().unwrap();
        assert_eq!(sized.len(), 1, "sized once: {sized:?}");
    }

    #[test]
    fn cancelled_scan_is_marked() {
        let (_t, root) = tmp();
        let r = run_scan(&input(&root), &AtomicBool::new(true), &VecSink::default());
        assert!(r.cancelled);
    }
}
