//! Clean pipeline: re-check every item, then delete up to 4 at once.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::delete;
use crate::git::GitCache;
use crate::model::{Candidate, CleanItemResult, CleanOutcome};
use crate::platform;
use crate::safety;
use crate::size::{self, Measured, Seen};
use crate::sources::project::SkipSet;

/// Why an item not started before the user stopped the clean was skipped.
pub const STOPPED: &str = "Stopped by you";

/// `run_clean_live` with fixed exclusions.
#[cfg(test)]
pub fn run_clean(
    cands: &[Candidate],
    skip: &SkipSet,
    dry_run: bool,
    on_item: &(dyn Fn(&CleanItemResult) + Sync),
) -> Vec<CleanItemResult> {
    run_each(cands, &AtomicBool::new(false), on_item, &|c, git| clean_one(c, skip, git, dry_run))
}

/// Re-checks and deletes each candidate, up to 4 at once. Each item's bytes
/// are measured on their own (a fresh `Seen` per item), so a file hard-linked
/// into two ticked items counts in both: summed totals may overstate.
///
/// The exclusions are fetched again right before each item (`skip_now`), so
/// one added while the clean runs ("Never sweep this") still protects the
/// items not yet started. An `Err` skips the item.
///
/// Once `stop` is set, no further item starts: items already running finish,
/// every other one is skipped ("Stopped by you").
pub fn run_clean_live(
    cands: &[Candidate],
    skip_now: &(dyn Fn() -> Result<SkipSet, String> + Sync),
    stop: &AtomicBool,
    dry_run: bool,
    on_item: &(dyn Fn(&CleanItemResult) + Sync),
) -> Vec<CleanItemResult> {
    run_each(cands, stop, on_item, &|c, git| match skip_now() {
        Ok(skip) => clean_one(c, &skip, git, dry_run),
        Err(reason) => CleanOutcome::Skipped { reason },
    })
}

fn run_each(
    cands: &[Candidate],
    stop: &AtomicBool,
    on_item: &(dyn Fn(&CleanItemResult) + Sync),
    one: &(dyn Fn(&Candidate, &GitCache) -> CleanOutcome + Sync),
) -> Vec<CleanItemResult> {
    let git = GitCache::default();
    let work = || {
        cands
            .par_iter()
            .map(|c| {
                let outcome = if stop.load(Ordering::SeqCst) {
                    CleanOutcome::Skipped { reason: STOPPED.to_string() }
                } else {
                    one(c, &git)
                };
                let r = CleanItemResult { id: c.id.clone(), outcome };
                on_item(&r);
                r
            })
            .collect()
    };
    match rayon::ThreadPoolBuilder::new().num_threads(4).build() {
        Ok(pool) => pool.install(work),
        // No dedicated pool (out of threads/handles): run on the global one.
        Err(_) => work(),
    }
}

fn measure(path: &Path) -> Option<Measured> {
    size::size_of(path, &Seen::default(), &AtomicBool::new(false)).ok()
}

/// The folder at `path` is still the one scanned: present, not itself a link,
/// same canonical path, and no link on any ancestor.
fn still_same_folder(path: &Path, c: &Candidate) -> Result<(), &'static str> {
    match platform::is_reparse(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("No longer exists"),
        Err(_) => return Err("Path can't be read"),
        Ok(true) => return Err("Moved or replaced since the scan"),
        Ok(false) => {}
    }
    let canon = fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    if canon.is_empty() || canon != c.canonical {
        return Err("Moved or replaced since the scan");
    }
    safety::no_links_on_path(path)
}

fn clean_one(c: &Candidate, skip: &SkipSet, git: &GitCache, dry_run: bool) -> CleanOutcome {
    let path = Path::new(&c.path);
    let skipped = |r: &str| CleanOutcome::Skipped { reason: r.to_string() };
    // Never act on a row the scan refused, whatever the caller sent.
    if !c.eligible {
        return skipped(c.reason.as_deref().unwrap_or("Not eligible"));
    }
    if let Err(reason) = still_same_folder(path, c) {
        return skipped(reason);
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
    // The checks above (git, a full measure) can take tens of seconds: re-check
    // the folder and its ancestors for links right before deleting. A gap
    // remains between this check and `delete_tree`; there `remove_dir_all`
    // removes a link swapped in at the top as a link, never following it, but
    // an ancestor swapped in that window is resolved by name.
    if let Err(reason) = still_same_folder(path, c) {
        return skipped(reason);
    }
    let before = m.bytes;
    if dry_run {
        return CleanOutcome::DryRun { bytes: before };
    }
    match delete::delete_tree(path) {
        Ok(()) => CleanOutcome::Freed { bytes: before },
        // Reported an error but the folder is gone (e.g. a late error on the
        // top folder after its contents went): everything was freed.
        Err(_) if fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound) => {
            CleanOutcome::Freed { bytes: before }
        }
        Err(e) => {
            let remaining = measure(path).map_or(before, |m| m.bytes);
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
    fn exclusion_added_mid_clean_is_honoured() {
        // "Never sweep this" during a clean: the exclusions are read again
        // for every item, not only when the clean started.
        // Two items; the exclusion (covering both) appears after the first
        // item read the settings. Read once at the start, both would run.
        let (_t, root) = tmp();
        for p in ["p1", "p2"] {
            write(&root.join(p).join("package.json"), 2);
            write(&root.join(p).join("node_modules/a.bin"), 10);
        }
        let c = scan(&root);
        assert_eq!(c.len(), 2);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let now = || {
            let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let excluded = if n == 0 { vec![] } else { vec![root.clone()] };
            Ok(SkipSet::new(excluded, &[], None))
        };
        let r = run_clean_live(&c, &now, &AtomicBool::new(false), true, &|_| {});
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        let ran = r.iter().filter(|x| matches!(x.outcome, CleanOutcome::DryRun { .. })).count();
        let skipped = r.iter().filter(|x| matches!(x.outcome, CleanOutcome::Skipped { .. })).count();
        assert_eq!((ran, skipped), (1, 1), "{r:?}");
    }

    #[test]
    fn unreadable_exclusions_skip_the_item() {
        let (_t, root) = tmp();
        let p = project(&root);
        let c = scan(&root);
        let r = run_clean_live(&c, &|| Err("Couldn't read settings, try again".into()), &AtomicBool::new(false), false, &|_| {});
        assert!(
            matches!(&r[0].outcome, CleanOutcome::Skipped { reason } if reason.contains("settings")),
            "{:?}",
            r[0].outcome
        );
        assert!(p.join("node_modules/a.bin").exists());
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
    fn ineligible_candidate_is_skipped_untouched() {
        let (_t, root) = tmp();
        let p = project(&root);
        let mut c = scan(&root);
        assert!(c[0].eligible, "setup: eligible at scan time");
        c[0].eligible = false;
        c[0].reason = Some("Contains a git repository".into());
        for dry_run in [true, false] {
            let r = run_clean(&c, &none(), dry_run, &|_| {});
            assert_eq!(
                r[0].outcome,
                CleanOutcome::Skipped { reason: "Contains a git repository".into() },
                "dry_run={dry_run}"
            );
        }
        c[0].reason = None;
        let r = run_clean(&c, &none(), false, &|_| {});
        assert_eq!(r[0].outcome, CleanOutcome::Skipped { reason: "Not eligible".into() });
        assert!(p.join("node_modules/a.bin").exists());
    }

    #[test]
    fn stopping_mid_clean_starts_no_further_item() {
        // Stop is pressed while the 2nd item is being checked: that item and
        // any others already running finish; nothing else is touched. With 4
        // workers, at most 3 more items can be past the stop check.
        let (_t, root) = tmp();
        let n = 12;
        for i in 0..n {
            write(&root.join(format!("p{i}/package.json")), 2);
            write(&root.join(format!("p{i}/node_modules/a.bin")), 10);
        }
        let c = scan(&root);
        assert_eq!(c.len(), n);
        let stop = AtomicBool::new(false);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let now = || {
            if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                stop.store(true, Ordering::SeqCst);
            }
            Ok(none())
        };
        let r = run_clean_live(&c, &now, &stop, false, &|_| {});
        assert_eq!(r.len(), n);
        let mut stopped = 0;
        for (cand, res) in c.iter().zip(&r) {
            assert_eq!(cand.id, res.id);
            let gone = !Path::new(&cand.path).exists();
            match &res.outcome {
                CleanOutcome::Skipped { reason } if reason == STOPPED => {
                    stopped += 1;
                    assert!(!gone, "a stopped item was deleted: {}", cand.path);
                }
                CleanOutcome::Freed { .. } => assert!(gone),
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(stopped >= n - 5, "only {stopped} of {n} stopped: {r:?}");
        assert_eq!(calls.load(Ordering::SeqCst), n - stopped, "a stopped item was checked");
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
