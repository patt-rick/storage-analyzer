//! Clean pipeline: every item is re-checked and cleaned by its own source.
//! Project folders go up to 4 at once; other kinds (tool commands) one at a
//! time, after them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rayon::prelude::*;

use crate::git::GitCache;
use crate::model::{Candidate, CleanItemResult, CleanOutcome};
use crate::sources::{self, SourcesNow};

/// Why an item not started before the user stopped the clean was skipped.
pub const STOPPED: &str = "Stopped by you";

/// Cleans `cands` and reports each result as it finishes.
///
/// Every item gets sources built from the settings as they are right before
/// it starts (`sources_now`, given the clean's one git cache), so an
/// exclusion added mid-clean ("Never sweep this") still protects the items
/// not yet started; an `Err` skips the item.
///
/// Once `stop` is set, no further item starts, in either phase: items
/// already running finish (a cache tool runs to its end or its timeout),
/// every other one is skipped ("Stopped by you").
///
/// Results come back parallel kinds first, then the rest one at a time:
/// caches in the caller's order, then Docker (containers, images, build
/// cache). Each item's bytes are measured on their own, so a file hard-linked
/// into two cleaned items counts in both: summed totals may overstate.
pub fn run_clean(
    cands: &[Candidate],
    sources_now: &SourcesNow,
    stop: &AtomicBool,
    dry_run: bool,
    on_item: &(dyn Fn(&CleanItemResult) + Sync),
) -> Vec<CleanItemResult> {
    let git = Arc::new(GitCache::default());
    let one = |c: &Candidate| {
        let outcome = if stop.load(Ordering::SeqCst) {
            CleanOutcome::Skipped { reason: STOPPED.to_string() }
        } else {
            clean_one(c, sources_now, &git, dry_run)
        };
        let r = CleanItemResult { id: c.id.clone(), outcome };
        on_item(&r);
        r
    };
    let (par, mut seq): (Vec<&Candidate>, Vec<&Candidate>) =
        cands.iter().partition(|c| sources::cleans_in_parallel(c.kind));
    // Caches as given, then Docker: containers, images, the build cache.
    seq.sort_by_key(|c| sources::clean_rank(c));
    let work = || par.par_iter().map(|&c| one(c)).collect::<Vec<_>>();
    let mut out = match rayon::ThreadPoolBuilder::new().num_threads(4).build() {
        Ok(pool) => pool.install(work),
        // No dedicated pool (out of threads/handles): run on the global one.
        Err(_) => work(),
    };
    // After the parallel kinds: deleting a pnpm project's node_modules
    // before the store is pruned lets the prune free more.
    for c in seq {
        out.push(one(c));
    }
    out
}

fn clean_one(c: &Candidate, sources_now: &SourcesNow, git: &Arc<GitCache>, dry_run: bool) -> CleanOutcome {
    // Never act on a row the scan refused, whatever the caller sent.
    if !c.eligible {
        return CleanOutcome::Skipped {
            reason: c.reason.clone().unwrap_or_else(|| "Not eligible".into()),
        };
    }
    // Settings as they are now: never defaults standing in for unread exclusions.
    let sources = match sources_now(git) {
        Ok(s) => s,
        Err(reason) => return CleanOutcome::Skipped { reason },
    };
    match sources::source_for(&sources, c.kind) {
        Some(s) => s.clean(c, dry_run),
        None => CleanOutcome::Skipped { reason: "Sweep can't clean this kind of item".into() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{now_secs, CandidateKind};
    use crate::sources::fake::FakeSource;
    use crate::sources::project::SkipSet;
    use crate::sources::{projects_only, Sources};
    use crate::sweep::{run_scan, ScanInput, ScanSink};
    use crate::testutil::{junction, tmp, write, Deny};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    struct Quiet;
    impl ScanSink for Quiet {
        fn found(&self, _: &Candidate) {}
        fn sized(&self, _: &str, _: u64, _: Option<&str>) {}
    }

    fn none() -> SkipSet {
        SkipSet::new(Vec::<PathBuf>::new(), &[], None)
    }

    /// The project source as a clean uses it (roots don't matter for cleaning).
    fn projects() -> Sources {
        projects_only(vec![], none())
    }

    /// A clean with no exclusions that is never stopped (what step 1's
    /// test-only `run_clean` was).
    fn run(c: &[Candidate], dry_run: bool, on_item: &(dyn Fn(&CleanItemResult) + Sync)) -> Vec<CleanItemResult> {
        let srcs = |_: &Arc<GitCache>| -> Result<Sources, String> { Ok(projects()) };
        run_clean(c, &srcs, &AtomicBool::new(false), dry_run, on_item)
    }

    fn scan(root: &Path) -> Vec<Candidate> {
        let input = ScanInput {
            scan_id: "s".into(),
            now: now_secs(),
            age_days: 30,
            sources: projects_only(vec![root.to_path_buf()], none()),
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
        let r = run(&c, false, &|_| {});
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
        let now = |_: &Arc<GitCache>| -> Result<Sources, String> {
            let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let excluded = if n == 0 { vec![] } else { vec![root.clone()] };
            Ok(projects_only(vec![], SkipSet::new(excluded, &[], None)))
        };
        let r = run_clean(&c, &now, &AtomicBool::new(false), true, &|_| {});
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
        let unreadable = |_: &Arc<GitCache>| -> Result<Sources, String> { Err("Couldn't read settings, try again".into()) };
        let r = run_clean(&c, &unreadable, &AtomicBool::new(false), false, &|_| {});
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
        let r = run(&c, true, &|_| {});
        assert!(matches!(r[0].outcome, CleanOutcome::DryRun { .. }));
        assert!(p.join("node_modules/a.bin").exists());
    }

    #[test]
    fn marker_removed_since_scan_is_skipped() {
        let (_t, root) = tmp();
        let p = project(&root);
        let c = scan(&root);
        fs::remove_file(p.join("package.json")).unwrap();
        let r = run(&c, false, &|_| {});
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
        let r = run(&c, false, &|_| {});
        assert!(matches!(r[0].outcome, CleanOutcome::Skipped { .. }));
        assert!(precious.join("keep.txt").exists());
    }

    #[test]
    fn repo_created_inside_since_scan_is_skipped() {
        let (_t, root) = tmp();
        let p = project(&root);
        let c = scan(&root);
        write(&p.join("node_modules/sub/.git/HEAD"), 2);
        let r = run(&c, false, &|_| {});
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
            let r = run(&c, dry_run, &|_| {});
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
            let r = run(&c, dry_run, &|_| {});
            assert_eq!(
                r[0].outcome,
                CleanOutcome::Skipped { reason: "Contains a git repository".into() },
                "dry_run={dry_run}"
            );
        }
        c[0].reason = None;
        let r = run(&c, false, &|_| {});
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
        let now = |_: &Arc<GitCache>| -> Result<Sources, String> {
            if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                stop.store(true, Ordering::SeqCst);
            }
            Ok(projects())
        };
        let r = run_clean(&c, &now, &stop, false, &|_| {});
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
        run(&c, true, &|_| {
            n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        assert_eq!(n.into_inner(), 1);
    }

    #[test]
    fn kind_without_a_source_is_skipped() {
        let (_t, root) = tmp();
        let p = project(&root);
        let mut c = scan(&root);
        c[0].kind = CandidateKind::Cache;
        let r = run(&c, false, &|_| {});
        assert_eq!(r[0].outcome, CleanOutcome::Skipped { reason: "Sweep can't clean this kind of item".into() });
        assert!(p.join("node_modules/a.bin").exists());
    }

    /// The scanned project folder plus a cache row (cleaned by a fake source
    /// that frees nothing), the cache listed first by the caller.
    fn project_and_cache(root: &Path) -> Vec<Candidate> {
        project(root);
        let mut cands = scan(root);
        let mut cache = cands[0].clone();
        cache.id = "cache:x".into();
        cache.kind = CandidateKind::Cache;
        cands.insert(0, cache);
        cands
    }

    fn with_fake_cache() -> Sources {
        let mut s = projects();
        s.push(Box::new(FakeSource::new(CandidateKind::Cache, vec![])));
        s
    }

    #[test]
    fn parallel_kinds_are_cleaned_before_sequential_ones() {
        let (_t, root) = tmp();
        let cands = project_and_cache(&root);
        let srcs = |_: &Arc<GitCache>| -> Result<Sources, String> { Ok(with_fake_cache()) };
        let order = Mutex::new(Vec::new());
        let out = run_clean(&cands, &srcs, &AtomicBool::new(false), true, &|r| {
            order.lock().unwrap().push(r.id.clone())
        });
        assert_eq!(order.into_inner().unwrap(), vec![cands[1].id.clone(), "cache:x".to_string()]);
        assert!(matches!(out[0].outcome, CleanOutcome::DryRun { .. }));
        assert_eq!(out[1].outcome, CleanOutcome::Freed { bytes: 0 });
    }

    #[test]
    fn stop_also_skips_items_cleaned_one_at_a_time() {
        // Stop is pressed while the project folder is being cleaned: the
        // cache after it never starts.
        let (_t, root) = tmp();
        let cands = project_and_cache(&root);
        let stop = AtomicBool::new(false);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let srcs = |_: &Arc<GitCache>| -> Result<Sources, String> {
            calls.fetch_add(1, Ordering::SeqCst);
            stop.store(true, Ordering::SeqCst);
            Ok(with_fake_cache())
        };
        let out = run_clean(&cands, &srcs, &stop, true, &|_| {});
        assert!(matches!(out[0].outcome, CleanOutcome::DryRun { .. }), "{:?}", out[0].outcome);
        assert_eq!(out[1].outcome, CleanOutcome::Skipped { reason: STOPPED.into() });
        assert_eq!(calls.load(Ordering::SeqCst), 1, "the stopped cache read no settings");
    }

    #[test]
    fn every_item_of_one_clean_shares_one_git_cache() {
        let (_t, root) = tmp();
        for p in ["p1", "p2"] {
            write(&root.join(p).join("package.json"), 2);
            write(&root.join(p).join("node_modules/a.bin"), 10);
        }
        let c = scan(&root);
        let seen = Mutex::new(Vec::new());
        let srcs = |g: &Arc<GitCache>| -> Result<Sources, String> {
            seen.lock().unwrap().push(Arc::as_ptr(g) as usize);
            Ok(projects())
        };
        run_clean(&c, &srcs, &AtomicBool::new(false), true, &|_| {});
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0], seen[1]);
    }

    /// The contract every real source keeps, whatever it cleans with.
    mod contract {
        use super::*;
        use crate::proc::{Output, ProcError, Tools};
        use crate::running::{ProcInfo, Processes};
        use crate::sources::caches::{CacheEnv, CacheSource};
        use std::sync::atomic::AtomicUsize;

        /// Every tool is installed (or none is); a run succeeds and deletes nothing.
        struct CountingTools {
            installed: bool,
            runs: Arc<AtomicUsize>,
        }
        impl Tools for CountingTools {
            fn find(&self, name: &str) -> Option<PathBuf> {
                self.installed.then(|| PathBuf::from(format!(r"C:\fake\{name}.cmd")))
            }
            fn run_for(&self, _: &Path, _: &[String], _: &Path, _: &[(&str, &str)], _: &[&str], _: std::time::Duration) -> Result<Output, ProcError> {
                self.runs.fetch_add(1, Ordering::SeqCst);
                Ok(Output { code: Some(0), stdout: vec![], stderr: vec![] })
            }
        }
        struct NoneRunning;
        impl Processes for NoneRunning {
            fn snapshot(&self) -> Result<Vec<ProcInfo>, String> {
                Ok(vec![])
            }
        }

        /// Builds a subject's sources with these path exclusions.
        type Build = Box<dyn Fn(&[String]) -> Sources + Sync>;

        /// One row of one real source, as a scan found it.
        struct Subject {
            name: &'static str,
            /// The folder the row cleans; holds `keep.bin`.
            folder: PathBuf,
            row: Candidate,
            build: Build,
            tool_runs: Arc<AtomicUsize>,
        }

        impl Subject {
            fn clean(&self, row: &Candidate, sources_now: &SourcesNow, dry_run: bool) -> CleanOutcome {
                run_clean(std::slice::from_ref(row), sources_now, &AtomicBool::new(false), dry_run, &|_| {})
                    .remove(0)
                    .outcome
            }
            fn clean_with(&self, exclusions: &[String], dry_run: bool) -> CleanOutcome {
                self.clean(&self.row, &|_: &Arc<GitCache>| Ok((self.build)(exclusions)), dry_run)
            }
        }

        fn scanned(sources: Sources, id: Option<&str>) -> Candidate {
            let input = ScanInput { scan_id: "s".into(), now: now_secs(), age_days: 30, sources };
            let r = run_scan(&input, &AtomicBool::new(false), &Quiet);
            let c = r.candidates.into_iter().find(|c| id.is_none_or(|id| c.id == id)).expect("scanned");
            assert!(c.eligible, "setup: {:?}", c.reason);
            c
        }

        fn project_subject(root: &Path) -> Subject {
            write(&root.join("p/package.json"), 2);
            let folder = root.join("p").join("node_modules");
            write(&folder.join("keep.bin"), 10);
            let row = scanned(projects_only(vec![root.to_path_buf()], none()), None);
            let build: Build = Box::new(|excl: &[String]| projects_only(vec![], SkipSet::user_only(excl, &[])));
            Subject { name: "project folder", folder, row, build, tool_runs: Arc::default() }
        }

        /// The cache `key` at `tail` under a temporary `%LOCALAPPDATA%` and
        /// profile, its tool installed or not.
        fn cache_subject(root: &Path, name: &'static str, key: &str, tail: &str, installed: bool) -> Subject {
            fs::create_dir_all(root.join("sys")).unwrap();
            let env = CacheEnv {
                local_app_data: Some(root.join("Local")),
                user_profile: Some(root.join("me")),
                system_root: Some(root.join("sys")),
            };
            let folder = root.join(tail);
            write(&folder.join("keep.bin"), 10);
            let runs = Arc::new(AtomicUsize::new(0));
            let r = runs.clone();
            let build: Build = Box::new(move |excl: &[String]| {
                let tools = CountingTools { installed, runs: r.clone() };
                let src = CacheSource::new(env.clone(), SkipSet::user_only(excl, &[]), Box::new(tools), Box::new(NoneRunning));
                vec![Box::new(src) as Box<dyn crate::sources::Source>]
            });
            let row = scanned(build(&[]), Some(&format!("cache:{key}")));
            Subject { name, folder, row, build, tool_runs: runs }
        }

        /// Every real source: project folders, a cache its tool cleans, one
        /// deleted by hand because its tool is missing, and one Sweep deletes.
        fn subjects(root: &Path) -> Vec<Subject> {
            vec![
                project_subject(&root.join("proj")),
                cache_subject(&root.join("npm"), "npm (tool)", "npm", r"Local\npm-cache", true),
                cache_subject(&root.join("yarn"), "yarn (no tool)", "yarn", r"Local\Yarn\Cache", false),
                cache_subject(&root.join("cargo"), "cargo (Sweep deletes)", "cargo-registry-cache", r"me\.cargo\registry\cache", true),
            ]
        }

        /// For every subject: `change` after the scan (returning a file that
        /// must survive), then a real clean: Skipped, nothing deleted, no tool run.
        fn refuses_after(what: &str, change: impl Fn(&Subject) -> PathBuf, clean: impl Fn(&Subject) -> CleanOutcome) {
            let (_t, root) = tmp();
            for s in subjects(&root) {
                let as_scanned = s.clean_with(&[], true);
                assert!(matches!(as_scanned, CleanOutcome::DryRun { .. }), "setup: {}: {as_scanned:?}", s.name);
                let kept = change(&s);
                let out = clean(&s);
                assert!(matches!(out, CleanOutcome::Skipped { .. }), "{what}: {}: {out:?}", s.name);
                assert!(kept.exists(), "{what}: {}: deleted {}", s.name, kept.display());
                assert_eq!(s.tool_runs.load(Ordering::SeqCst), 0, "{what}: {}: a tool ran", s.name);
            }
        }

        /// The control for the refusals below: the same rows, unchanged, are
        /// cleaned (caches.rs tests `CacheSource::clean` alone; this runs the
        /// whole `run_clean` path).
        #[test]
        fn an_unchanged_row_is_cleaned() {
            let (_t, root) = tmp();
            for s in subjects(&root) {
                let out = s.clean_with(&[], false);
                assert!(matches!(out, CleanOutcome::Freed { .. }), "{}: {out:?}", s.name);
                let runs = s.tool_runs.load(Ordering::SeqCst);
                if s.name == "npm (tool)" {
                    // The fake tool succeeds and deletes nothing.
                    assert_eq!(runs, 1, "{}", s.name);
                    assert!(s.folder.join("keep.bin").exists(), "{}: deleted by hand", s.name);
                } else {
                    assert_eq!(runs, 0, "{}: a tool ran", s.name);
                    assert!(!s.folder.exists(), "{}: not deleted", s.name);
                }
            }
        }

        #[test]
        fn folder_swapped_for_a_junction_after_the_scan() {
            refuses_after(
                "junction",
                |s| {
                    let precious = s.folder.with_file_name("precious");
                    write(&precious.join("keep.txt"), 10);
                    fs::remove_dir_all(&s.folder).unwrap();
                    junction(&s.folder, &precious);
                    precious.join("keep.txt")
                },
                |s| s.clean_with(&[], false),
            );
        }

        #[test]
        fn an_ancestor_turned_into_a_link_after_the_scan() {
            refuses_after(
                "ancestor link",
                |s| {
                    let parent = s.folder.parent().unwrap();
                    let real = parent.with_file_name("moved-real");
                    fs::rename(parent, &real).unwrap();
                    junction(parent, &real);
                    real.join(s.folder.file_name().unwrap()).join("keep.bin")
                },
                |s| s.clean_with(&[], false),
            );
        }

        #[test]
        fn an_exclusion_added_after_the_scan() {
            refuses_after(
                "exclusion",
                |s| s.folder.join("keep.bin"),
                |s| s.clean_with(&[s.folder.to_string_lossy().into_owned()], false),
            );
        }

        #[test]
        fn unreadable_settings() {
            refuses_after(
                "settings",
                |s| s.folder.join("keep.bin"),
                |s| s.clean(&s.row, &|_: &Arc<GitCache>| Err("Couldn't read settings, try again".into()), false),
            );
        }

        #[test]
        fn an_ineligible_row() {
            refuses_after(
                "ineligible",
                |s| s.folder.join("keep.bin"),
                |s| {
                    let row = Candidate { eligible: false, reason: Some("Contains a git repository".into()), ..s.row.clone() };
                    s.clean(&row, &|_: &Arc<GitCache>| Ok((s.build)(&[])), false)
                },
            );
        }
    }

    #[test]
    fn one_at_a_time_items_run_caches_then_docker_containers_then_images() {
        use crate::git::GitBadge;
        use crate::sources::docker::{BUILD_CACHE_ID, CONTAINER_PREFIX, DANGLING_ID, UNUSED_ID};
        let item = |id: &str, kind: CandidateKind| Candidate {
            id: id.into(),
            kind,
            path: id.into(),
            folder: id.into(),
            project: "x".into(),
            size: Some(1),
            badge: GitBadge::NotApplicable,
            last_touched: None,
            eligible: true,
            reason: None,
            note: None,
            pre_ticked: true,
            tick_reason: None,
            canonical: String::new(),
            docker: None,
        };
        let container = format!("{CONTAINER_PREFIX}abc");
        let cands = vec![
            item(BUILD_CACHE_ID, CandidateKind::Docker),
            item(UNUSED_ID, CandidateKind::Docker),
            item("cache:npm", CandidateKind::Cache),
            item(&container, CandidateKind::Docker),
            item("cache:yarn", CandidateKind::Cache),
            item(DANGLING_ID, CandidateKind::Docker),
        ];
        let order = Mutex::new(Vec::new());
        let srcs = |_: &Arc<GitCache>| -> Result<Sources, String> {
            Ok(vec![
                Box::new(FakeSource::new(CandidateKind::Docker, vec![])),
                Box::new(FakeSource::new(CandidateKind::Cache, vec![])),
            ])
        };
        run_clean(&cands, &srcs, &AtomicBool::new(false), false, &|r| order.lock().unwrap().push(r.id.clone()));
        assert_eq!(
            order.into_inner().unwrap(),
            ["cache:npm", "cache:yarn", container.as_str(), UNUSED_ID, DANGLING_ID, BUILD_CACHE_ID],
            "caches as given, then containers, images (stable), the build cache"
        );
    }
}
