//! Clean pipeline: re-check every item, then delete up to 4 at once.

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use rayon::prelude::*;

use crate::delete;
use crate::git::GitCache;
use crate::model::{Candidate, CleanItemResult, CleanOutcome};
use crate::safety;
use crate::size::{self, Measured, Seen};
use crate::sources::project::SkipSet;

pub fn run_clean(
    cands: &[Candidate],
    skip: &SkipSet,
    dry_run: bool,
    on_item: &(dyn Fn(&CleanItemResult) + Sync),
) -> Vec<CleanItemResult> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .expect("clean thread pool");
    let git = GitCache::default();
    pool.install(|| {
        cands
            .par_iter()
            .map(|c| {
                let r = CleanItemResult { id: c.id.clone(), outcome: clean_one(c, skip, &git, dry_run) };
                on_item(&r);
                r
            })
            .collect()
    })
}

fn measure(path: &Path) -> Option<Measured> {
    size::size_of(path, &Seen::default(), &AtomicBool::new(false)).ok()
}

fn clean_one(c: &Candidate, skip: &SkipSet, git: &GitCache, dry_run: bool) -> CleanOutcome {
    let path = Path::new(&c.path);
    let skipped = |r: &str| CleanOutcome::Skipped { reason: r.to_string() };
    if fs::symlink_metadata(path).is_err() {
        return skipped("No longer exists");
    }
    let canon = fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    if canon.is_empty() || canon != c.canonical {
        return skipped("Moved or replaced since the scan");
    }
    if let Err(reason) = safety::assess(path, skip, git).eligible {
        return CleanOutcome::Skipped { reason };
    }
    // Fresh measurement; it also re-checks for a repository at any depth, and
    // for subfolders it can't list (a repository could hide in one).
    let Some(m) = measure(path) else {
        return skipped("Can't be read right now");
    };
    if m.has_git {
        return skipped("Contains a git repository");
    }
    if m.unreadable > 0 {
        return skipped("Part of it can't be read");
    }
    let before = m.bytes;
    if dry_run {
        return CleanOutcome::DryRun { bytes: before };
    }
    match delete::delete_tree(path) {
        Ok(()) => CleanOutcome::Freed { bytes: before },
        Err(e) => {
            let remaining = if path.exists() { measure(path).map_or(before, |m| m.bytes) } else { 0 };
            if remaining < before {
                CleanOutcome::Partial { freed: before - remaining, reason: e.to_string() }
            } else {
                CleanOutcome::Failed { reason: e.to_string() }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::now_secs;
    use crate::sweep::{run_scan, ScanInput, ScanSink};
    use crate::testutil::{junction, tmp, write, Deny};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    struct Quiet;
    impl ScanSink for Quiet {
        fn found(&self, _: &Candidate) {}
        fn sized(&self, _: &str, _: u64, _: Option<&str>) {}
    }

    fn none() -> SkipSet {
        SkipSet::new(Vec::<PathBuf>::new(), &[], None)
    }

    fn scan(root: &Path) -> Vec<Candidate> {
        let input = ScanInput {
            scan_id: "s".into(),
            roots: vec![root.to_path_buf()],
            skip: none(),
            age_days: 30,
            now: now_secs(),
        };
        run_scan(&input, &AtomicBool::new(false), &Quiet).candidates
    }

    fn project(root: &Path) -> PathBuf {
        let p = root.join("p");
        write(&p.join("package.json"), 2);
        write(&p.join("node_modules/a.bin"), 50_000);
        p
    }

    #[test]
    fn deletes_and_reports_freed() {
        let (_t, root) = tmp();
        let p = project(&root);
        let c = scan(&root);
        let r = run_clean(&c, &none(), false, &|_| {});
        assert!(matches!(r[0].outcome, CleanOutcome::Freed { bytes } if bytes >= 50_000));
        assert!(!p.join("node_modules").exists());
    }

    #[test]
    fn dry_run_deletes_nothing() {
        let (_t, root) = tmp();
        let p = project(&root);
        let c = scan(&root);
        let r = run_clean(&c, &none(), true, &|_| {});
        assert!(matches!(r[0].outcome, CleanOutcome::DryRun { .. }));
        assert!(p.join("node_modules/a.bin").exists());
    }

    #[test]
    fn marker_removed_since_scan_is_skipped() {
        let (_t, root) = tmp();
        let p = project(&root);
        let c = scan(&root);
        fs::remove_file(p.join("package.json")).unwrap();
        let r = run_clean(&c, &none(), false, &|_| {});
        assert!(matches!(r[0].outcome, CleanOutcome::Skipped { .. }));
        assert!(p.join("node_modules").exists());
    }

    #[test]
    fn folder_swapped_for_junction_is_skipped() {
        let (_t, root) = tmp();
        let p = project(&root);
        let c = scan(&root);
        let precious = root.join("precious");
        write(&precious.join("keep.txt"), 10);
        fs::remove_dir_all(p.join("node_modules")).unwrap();
        junction(&p.join("node_modules"), &precious);
        let r = run_clean(&c, &none(), false, &|_| {});
        assert!(matches!(r[0].outcome, CleanOutcome::Skipped { .. }));
        assert!(precious.join("keep.txt").exists());
    }

    #[test]
    fn repo_created_inside_since_scan_is_skipped() {
        let (_t, root) = tmp();
        let p = project(&root);
        let c = scan(&root);
        write(&p.join("node_modules/sub/.git/HEAD"), 2);
        let r = run_clean(&c, &none(), false, &|_| {});
        assert!(matches!(&r[0].outcome, CleanOutcome::Skipped { reason } if reason.contains("git")));
        assert!(p.join("node_modules/a.bin").exists());
    }

    #[test]
    fn subfolder_unreadable_since_scan_is_skipped() {
        // A .git could hide in a subfolder the re-measure can't list.
        let (_t, root) = tmp();
        let p = project(&root);
        fs::create_dir_all(p.join("node_modules/sub")).unwrap();
        let c = scan(&root);
        assert!(c[0].eligible, "setup: readable at scan time");
        fs::create_dir_all(p.join("node_modules/sub/.git")).unwrap();
        let _deny = Deny::new(&p.join("node_modules/sub"), "RD");
        for dry_run in [false, true] {
            let r = run_clean(&c, &none(), dry_run, &|_| {});
            assert!(
                matches!(&r[0].outcome, CleanOutcome::Skipped { reason } if reason == "Part of it can't be read"),
                "dry_run={dry_run}: {:?}",
                r[0].outcome
            );
        }
        assert!(p.join("node_modules/a.bin").exists());
    }

    #[test]
    fn progress_callback_fires_per_item() {
        let (_t, root) = tmp();
        project(&root);
        let c = scan(&root);
        let n = std::sync::atomic::AtomicUsize::new(0);
        run_clean(&c, &none(), true, &|_| {
            n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        assert_eq!(n.into_inner(), 1);
    }
}
