//! Scan pipeline: every source finds its candidates (in parallel), then all
//! are sized, project folders first. Reports through a `ScanSink` so the
//! Tauri layer can stream events and tests can collect.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use rayon::prelude::*;

use crate::defaults;
use crate::model::{now_secs, Candidate, CandidateKind, ScanResult};
use crate::size::{self, Seen};
use crate::sources::project::{outermost_container, Container, WalkStats};
use crate::sources::{self, ScanCtx, Sources};

pub trait ScanSink: Sync {
    fn found(&self, c: &Candidate);
    fn sized(&self, id: &str, size: u64, note: Option<&str>);
}

pub struct ScanInput {
    pub scan_id: String,
    pub now: i64,
    pub age_days: u32,
    pub sources: Sources,
}

/// Mark a candidate never-deletable after sizing, keeping an earlier reason.
fn refuse(c: &mut Candidate, reason: &str, now: i64, age_days: u32) {
    if c.eligible {
        c.eligible = false;
        c.reason = Some(reason.to_string());
    }
    defaults::apply_tick(c, now, age_days);
}

/// Why a dropped report refuses the row that stays, if it was refused:
/// which report of one folder arrives first is chance (sources detect in
/// parallel), and it must never decide whether the folder can be cleaned.
fn carried_refusal(dropped: &Candidate) -> Option<String> {
    (!dropped.eligible).then(|| dropped.reason.clone().unwrap_or_else(|| "Not eligible".into()))
}

/// The first report wins, by id and by folder (canonical path), before any
/// event goes out: no folder is listed, or cleaned, twice, even when two
/// sources reach it. A refused later report refuses the row kept.
struct FirstSeen {
    ids: HashMap<String, usize>,
    folders: HashMap<String, usize>,
    kept: Vec<Candidate>,
    now: i64,
    age_days: u32,
}

impl FirstSeen {
    fn new(now: i64, age_days: u32) -> Self {
        FirstSeen { ids: HashMap::new(), folders: HashMap::new(), kept: Vec::new(), now, age_days }
    }

    /// Keeps `c` and returns it, or drops it as a second report and returns `None`.
    fn admit(&mut self, c: Candidate) -> Option<&Candidate> {
        let folder = c.canonical.to_lowercase();
        let by_id = self.ids.get(&c.id).copied();
        let by_folder = if folder.is_empty() { None } else { self.folders.get(&folder).copied() };
        if by_id.is_some() || by_folder.is_some() {
            if let Some(reason) = carried_refusal(&c) {
                for i in by_id.into_iter().chain(by_folder) {
                    refuse(&mut self.kept[i], &reason, self.now, self.age_days);
                }
            }
            return None;
        }
        let i = self.kept.len();
        self.ids.insert(c.id.clone(), i);
        if !folder.is_empty() {
            self.folders.insert(folder, i);
        }
        self.kept.push(c);
        self.kept.last()
    }
}

/// Drop every candidate that lies inside another, or in the same folder as
/// one listed before it. A root inside a candidate (`C:\p` and
/// `C:\p\target\sub`) reports folders the outer candidate already covers;
/// judged on paths (step 1) and, across every kind, on canonical folders, so
/// no two cleans can overlap. Candidates without a canonical path are left
/// out of the second check: an empty path would key as `\`, a prefix of
/// every `\\?\` path. A refused row dropped this way refuses every row kept
/// that contains it ("Holds a refused folder: ..."), or that is the same
/// folder (its reason as is). The UI drops the others, and picks up those
/// refusals, at the `scan-done` reload.
fn drop_nested(cands: &mut Vec<Candidate>, now: i64, age_days: u32) {
    let n = cands.len();
    // `outer[i]`: the rows `i` lies inside (or is the same folder as), by
    // either check, with whether it lies strictly inside.
    let mut outer: Vec<Vec<(usize, bool)>> = vec![Vec::new(); n];
    let link = |c: Container, at: &dyn Fn(usize) -> usize| match c {
        Container::Same(j) => (at(j), false),
        Container::Inside(j) => (at(j), true),
    };
    let paths: Vec<PathBuf> = cands.iter().map(|c| PathBuf::from(&c.path)).collect();
    for (i, o) in outermost_container(&paths).into_iter().enumerate() {
        outer[i].extend(o.map(|c| link(c, &|j| j)));
    }
    let with_canon: Vec<usize> = (0..n).filter(|&i| !cands[i].canonical.is_empty()).collect();
    let canon: Vec<PathBuf> = with_canon.iter().map(|&i| PathBuf::from(&cands[i].canonical)).collect();
    for (k, o) in outermost_container(&canon).into_iter().enumerate() {
        outer[with_canon[k]].extend(o.map(|c| link(c, &|j| with_canon[j])));
    }
    let nested: Vec<bool> = outer.iter().map(|o| !o.is_empty()).collect();
    // An outermost row of one check may lie inside another row by the
    // other check: follow the containers until rows that stay. The reason
    // is about a folder inside once any step was strictly inside.
    for i in 0..n {
        let Some(reason) = nested[i].then(|| carried_refusal(&cands[i])).flatten() else { continue };
        let holds = format!("Holds a refused folder: {reason}");
        let mut seen = vec![[false; 2]; n];
        let mut todo = outer[i].clone();
        while let Some((j, inside)) = todo.pop() {
            if std::mem::replace(&mut seen[j][usize::from(inside)], true) {
                continue;
            }
            if nested[j] {
                todo.extend(outer[j].iter().map(|&(k, deeper)| (k, inside || deeper)));
            } else {
                refuse(&mut cands[j], if inside { &holds } else { &reason }, now, age_days);
            }
        }
    }
    let mut nested = nested.into_iter();
    cands.retain(|_| !nested.next().unwrap_or(false));
}

pub fn run_scan(input: &ScanInput, cancel: &AtomicBool, sink: &dyn ScanSink) -> ScanResult {
    let stats = WalkStats::default();
    let ctx = ScanCtx { now: input.now, age_days: input.age_days, cancel, stats: &stats };
    let first = Mutex::new(FirstSeen::new(input.now, input.age_days));
    input.sources.par_iter().for_each(|s| {
        s.detect(&ctx, &|c: Candidate| {
            // Announced as reported: a refusal a later report carries over
            // reaches the UI at the `scan-done` reload.
            let new = first.lock().unwrap().admit(c).cloned();
            if let Some(c) = new {
                sink.found(&c);
            }
        })
    });
    // Rows without a folder (Docker) arrive sized from their own tool's
    // figures: never walked, never folded into folders.
    let (mut folders, others): (Vec<Candidate>, Vec<Candidate>) =
        first.into_inner().unwrap().kept.into_iter().partition(|c| c.kind.has_folder());
    drop_nested(&mut folders, input.now, input.age_days);

    // One hard-link set for the whole scan, project folders measured first:
    // a file a pnpm project hard-links from the store counts toward the
    // project, so the store shows roughly what pruning can free.
    let seen = Seen::default();
    for projects in [true, false] {
        folders
            .par_iter_mut()
            .filter(|c| (c.kind == CandidateKind::ProjectFolder) == projects)
            .for_each(|c| size_one(c, input, &seen, cancel, sink));
    }
    for c in &others {
        if let Some(size) = c.size {
            sink.sized(&c.id, size, c.note.as_deref());
        }
    }
    let mut cands = folders;
    cands.extend(others);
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

fn size_one(c: &mut Candidate, input: &ScanInput, seen: &Seen, cancel: &AtomicBool, sink: &dyn ScanSink) {
    let (now, age_days) = (input.now, input.age_days);
    match size::size_of(Path::new(&c.path), seen, cancel) {
        Ok(m) => {
            c.size = Some(m.bytes);
            // A kind no source owns can't be checked: refused. A source whose
            // tick depends on the size re-ticks inside `after_measure`.
            let refusal = match sources::source_for(&input.sources, c.kind) {
                Some(s) => s.after_measure(c, &m, now, age_days),
                None => Some("Sweep can't check this kind of item"),
            };
            // The UI picks refusals and late ticks up from the final results
            // (`scan-done` → reload).
            if let Some(reason) = refusal {
                refuse(c, reason, now, age_days);
            }
            // A source may settle on another size than the folder's (npm:
            // only what its tool cleans).
            sink.sized(&c.id, c.size.unwrap_or(m.bytes), c.note.as_deref());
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
            refuse(c, "Can't be read", now, age_days);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::GitBadge;
    use crate::sources::fake::FakeSource;
    use crate::sources::project::SkipSet;
    use crate::sources::projects_only;
    use crate::testutil::{tmp, write, Deny};
    use std::fs;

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
        input_roots(vec![root.to_path_buf()])
    }

    fn input_roots(roots: Vec<PathBuf>) -> ScanInput {
        ScanInput {
            scan_id: "s1".into(),
            now: now_secs(),
            age_days: 30,
            sources: projects_only(roots, SkipSet::new(Vec::<PathBuf>::new(), &[], None)),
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
        let i = input_roots(vec![root.clone(), root.join("p/target/sub")]);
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
        assert!(why.starts_with("Current branch has no commits yet: "), "{why}");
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
        let inp = input_roots(vec![root.join("a"), root.join("a/b"), root.join("a")]);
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

    #[test]
    fn a_folder_two_sources_report_is_listed_once() {
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/a.bin"), 10);
        let mut inp = input(&root);
        let first = run_scan(&inp, &AtomicBool::new(false), &VecSink::default());
        let mut dup = first.candidates[0].clone();
        dup.id = "cache:dup".into();
        dup.kind = CandidateKind::Cache;
        inp.sources.push(Box::new(FakeSource::new(CandidateKind::Cache, vec![dup])));
        let sink = VecSink::default();
        let r = run_scan(&inp, &AtomicBool::new(false), &sink);
        assert_eq!(r.candidates.len(), 1, "{:?}", r.candidates.iter().map(|c| &c.id).collect::<Vec<_>>());
        assert_eq!(sink.found.lock().unwrap().len(), 1);
        assert_eq!(sink.sized.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_candidate_inside_another_of_any_kind_is_dropped() {
        // Another source reports a folder inside a project candidate (judged
        // on the canonical folder; its stated path is elsewhere).
        let (_t, root) = tmp();
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/sub/a.bin"), 10);
        let mut inp = input(&root);
        let outer = run_scan(&inp, &AtomicBool::new(false), &VecSink::default()).candidates[0].clone();
        let mut inner = outer.clone();
        inner.id = "cache:inner".into();
        inner.kind = CandidateKind::Cache;
        inner.path = root.join("elsewhere").to_string_lossy().into_owned();
        inner.canonical = format!(r"{}\sub", outer.canonical);
        inp.sources.push(Box::new(FakeSource::new(CandidateKind::Cache, vec![inner])));
        let r = run_scan(&inp, &AtomicBool::new(false), &VecSink::default());
        let ids: Vec<&str> = r.candidates.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec![outer.id.as_str()]);
    }

    #[test]
    fn caches_are_checked_regardless_of_roots_and_sized_after_projects() {
        use crate::proc::{Output, ProcError, Tools};
        use crate::running::{ProcInfo, Processes};
        use crate::sources::caches::{CacheEnv, CacheSource};

        struct PnpmOnly;
        impl Tools for PnpmOnly {
            fn find(&self, name: &str) -> Option<PathBuf> {
                (name == "pnpm").then(|| PathBuf::from(r"C:\fake\pnpm.cmd"))
            }
            fn run_for(&self, _: &Path, _: &[String], _: &Path, _: &[(&str, &str)], _: &[&str], _: std::time::Duration) -> Result<Output, ProcError> {
                Err(ProcError::NotFound)
            }
        }
        struct NoneRunning;
        impl Processes for NoneRunning {
            fn snapshot(&self) -> Result<Vec<ProcInfo>, String> {
                Ok(vec![])
            }
        }

        let (_t, root) = tmp();
        let store_file = root.join("Local/pnpm/store/v3/files/00/a");
        write(&store_file, 100_000);
        write(&root.join("work/p/package.json"), 2);
        fs::create_dir_all(root.join("work/p/node_modules/.pnpm")).unwrap();
        fs::hard_link(&store_file, root.join("work/p/node_modules/.pnpm/a")).unwrap();

        let mut inp = input(&root.join("work"));
        inp.sources.push(Box::new(CacheSource::new(
            CacheEnv { local_app_data: Some(root.join("Local")), ..CacheEnv::default() },
            SkipSet::user_only(&[], &[]),
            Box::new(PnpmOnly),
            Box::new(NoneRunning),
        )));
        let r = run_scan(&inp, &AtomicBool::new(false), &VecSink::default());
        let nm = r.candidates.iter().find(|c| c.kind == CandidateKind::ProjectFolder).unwrap();
        let store = r.candidates.iter().find(|c| c.id == "cache:pnpm").expect("cache found outside the roots");
        assert!(nm.size.unwrap() >= 100_000, "the shared file counts toward the project");
        assert!(store.size.unwrap() < 100_000, "and not again toward the store");
        assert!(store.eligible, "{:?}", store.reason);
        assert!(!store.pre_ticked);
    }

    #[test]
    fn the_size_sent_for_a_cache_is_the_one_its_source_settled_on() {
        // npm's row is sized by `_cacache` alone; the UI must get that size.
        use crate::proc::{Output, ProcError, Tools};
        use crate::running::{ProcInfo, Processes};
        use crate::sources::caches::{CacheEnv, CacheSource};

        struct NpmOnly;
        impl Tools for NpmOnly {
            fn find(&self, name: &str) -> Option<PathBuf> {
                (name == "npm").then(|| PathBuf::from(r"C:\fake\npm.cmd"))
            }
            fn run_for(&self, _: &Path, _: &[String], _: &Path, _: &[(&str, &str)], _: &[&str], _: std::time::Duration) -> Result<Output, ProcError> {
                Err(ProcError::NotFound)
            }
        }
        struct NoneRunning;
        impl Processes for NoneRunning {
            fn snapshot(&self) -> Result<Vec<ProcInfo>, String> {
                Ok(vec![])
            }
        }

        let (_t, root) = tmp();
        write(&root.join("Local/npm-cache/_cacache/a.bin"), 100_000);
        write(&root.join("Local/npm-cache/_npx/b.bin"), 2_000_000);
        fs::create_dir_all(root.join("work")).unwrap();
        let mut inp = input(&root.join("work"));
        inp.sources.push(Box::new(CacheSource::new(
            CacheEnv { local_app_data: Some(root.join("Local")), ..CacheEnv::default() },
            SkipSet::user_only(&[], &[]),
            Box::new(NpmOnly),
            Box::new(NoneRunning),
        )));
        let sink = VecSink::default();
        let r = run_scan(&inp, &AtomicBool::new(false), &sink);
        let npm = r.candidates.iter().find(|c| c.id == "cache:npm").unwrap();
        let size = npm.size.unwrap();
        assert!((100_000..2_000_000).contains(&size), "{size}");
        let sent = sink.sized.lock().unwrap().iter().find(|(id, _)| id == "cache:npm").map(|(_, s)| *s);
        assert_eq!(sent, Some(size));
    }

    /// A scanned project folder, reported again as an eligible row of a
    /// source that owns `Cache` (so a fake can report every row).
    fn listed_folder(root: &Path, id: &str) -> Candidate {
        write(&root.join("p/package.json"), 2);
        write(&root.join("p/node_modules/sub/a.bin"), 10);
        let mut c = run_scan(&input(root), &AtomicBool::new(false), &VecSink::default()).candidates[0].clone();
        c.id = id.into();
        c.kind = CandidateKind::Cache;
        assert!(c.eligible, "setup: {:?}", c.reason);
        c
    }

    fn refused_copy(c: &Candidate, id: &str) -> Candidate {
        Candidate {
            id: id.into(),
            eligible: false,
            reason: Some("Is a link or cloud folder".into()),
            pre_ticked: false,
            tick_reason: None,
            ..c.clone()
        }
    }

    /// One source reporting `items` in this order.
    fn scan_reports(items: Vec<Candidate>) -> ScanResult {
        let inp = ScanInput {
            scan_id: "s1".into(),
            now: now_secs(),
            age_days: 30,
            sources: vec![Box::new(FakeSource::new(CandidateKind::Cache, items))],
        };
        run_scan(&inp, &AtomicBool::new(false), &VecSink::default())
    }

    const REFUSED: &str = "Is a link or cloud folder";
    const HOLDS_REFUSED: &str = "Holds a refused folder: Is a link or cloud folder";

    fn assert_one_refused(r: &ScanResult, order: &str) {
        assert_one_refused_as(r, order, REFUSED);
    }

    fn assert_one_refused_as(r: &ScanResult, order: &str, reason: &str) {
        let rows: Vec<(&str, bool, Option<&str>)> =
            r.candidates.iter().map(|c| (c.id.as_str(), c.eligible, c.reason.as_deref())).collect();
        assert_eq!(r.candidates.len(), 1, "{order}: {rows:?}");
        let c = &r.candidates[0];
        assert!(!c.eligible, "{order}: {rows:?}");
        assert!(!c.pre_ticked, "{order}");
        assert_eq!(c.reason.as_deref(), Some(reason), "{order}");
    }

    #[test]
    fn a_refused_second_report_of_a_listed_row_refuses_it_in_either_order() {
        // Sources detect in parallel, so which report of one folder comes
        // first is chance: it must never decide whether the folder is cleaned.
        let (_t, root) = tmp();
        let ok = listed_folder(&root, "cache:a");
        let same_folder = refused_copy(&ok, "cache:b");
        let same_id = Candidate { canonical: String::new(), ..refused_copy(&ok, "cache:a") };
        for bad in [same_folder, same_id] {
            assert_one_refused(&scan_reports(vec![ok.clone(), bad.clone()]), "eligible first");
            assert_one_refused(&scan_reports(vec![bad, ok.clone()]), "refused first");
        }
    }

    #[test]
    fn a_refused_row_inside_a_listed_one_refuses_it_in_either_order() {
        let (_t, root) = tmp();
        let outer = listed_folder(&root, "cache:outer");
        let by_folder = Candidate {
            path: root.join("elsewhere").to_string_lossy().into_owned(),
            canonical: format!(r"{}\sub", outer.canonical),
            ..refused_copy(&outer, "cache:inner")
        };
        // A refused row without a canonical path is judged on its path.
        let by_path = Candidate {
            path: format!(r"{}\sub", outer.path),
            canonical: String::new(),
            ..refused_copy(&outer, "cache:inner")
        };
        for inner in [by_folder, by_path] {
            for (items, order) in [
                (vec![outer.clone(), inner.clone()], "outer first"),
                (vec![inner.clone(), outer.clone()], "inner first"),
            ] {
                let r = scan_reports(items);
                // Carried onto the container, the reason says it is about a
                // folder inside it.
                assert_one_refused_as(&r, order, HOLDS_REFUSED);
                assert_eq!(r.candidates[0].id, "cache:outer", "{order}");
            }
        }
    }

    /// `ok` reported again under another id at an equal path key: the
    /// folder-and-id check of the first report misses both.
    fn equal_path_copies(ok: &Candidate, id: &str) -> [Candidate; 2] {
        let by_path = Candidate { canonical: String::new(), ..ok.clone() };
        let by_folder = Candidate {
            path: format!("{}-elsewhere", ok.path),
            canonical: format!(r"{}\", ok.canonical),
            ..ok.clone()
        };
        [by_path, by_folder].map(|c| Candidate { id: id.into(), ..c })
    }

    #[test]
    fn rows_at_an_equal_path_are_one_row_and_share_a_refusal_in_either_order() {
        let (_t, root) = tmp();
        let ok = listed_folder(&root, "cache:a");
        for bad in equal_path_copies(&refused_copy(&ok, "cache:b"), "cache:b") {
            for (items, order, first) in [
                (vec![ok.clone(), bad.clone()], "eligible first", "cache:a"),
                (vec![bad.clone(), ok.clone()], "refused first", "cache:b"),
            ] {
                let r = scan_reports(items);
                assert_one_refused(&r, order);
                assert_eq!(r.candidates[0].id, first, "{order}: the first report is kept");
            }
        }
    }

    #[test]
    fn a_refused_row_inside_rows_at_an_equal_path_refuses_the_one_kept_in_either_order() {
        let (_t, root) = tmp();
        let a = listed_folder(&root, "cache:a");
        let inner = Candidate {
            path: format!(r"{}\sub", a.path),
            canonical: format!(r"{}\sub", a.canonical),
            ..refused_copy(&a, "cache:inner")
        };
        for b in equal_path_copies(&a, "cache:b") {
            for items in [
                vec![a.clone(), b.clone(), inner.clone()],
                vec![b.clone(), a.clone(), inner.clone()],
                vec![inner.clone(), a.clone(), b.clone()],
                vec![inner.clone(), b.clone(), a.clone()],
            ] {
                let order: Vec<String> = items.iter().map(|c| c.id.clone()).collect();
                let first = order.iter().find(|id| *id != "cache:inner").unwrap().clone();
                let order = order.join(",");
                let r = scan_reports(items);
                assert_one_refused_as(&r, &order, HOLDS_REFUSED);
                assert_eq!(r.candidates[0].id, first, "{order}");
            }
        }
    }

    #[test]
    fn docker_rows_are_neither_walked_nor_folded_into_folders() {
        let (_t, root) = tmp();
        let docker = |id: &str, path: &str, size: u64| Candidate {
            id: id.into(),
            kind: CandidateKind::Docker,
            path: path.into(),
            folder: id.into(),
            project: "Docker".into(),
            size: Some(size),
            badge: GitBadge::NotApplicable,
            last_touched: None,
            eligible: true,
            reason: None,
            note: Some("n".into()),
            pre_ticked: true,
            tick_reason: None,
            canonical: String::new(),
            docker: None,
        };
        // Paths that would nest, or name a real folder, if they were folders.
        let rows = vec![
            docker("docker:a", "Docker (x): a", 5),
            docker("docker:b", r"Docker (x): a\b", 7),
            docker("docker:c", &root.to_string_lossy(), 9),
        ];
        let input = ScanInput {
            scan_id: "s1".into(),
            now: now_secs(),
            age_days: 30,
            sources: vec![Box::new(FakeSource::new(CandidateKind::Docker, rows))],
        };
        let sink = VecSink::default();
        let r = run_scan(&input, &AtomicBool::new(false), &sink);
        let mut got: Vec<(String, Option<u64>, bool)> =
            r.candidates.iter().map(|c| (c.id.clone(), c.size, c.eligible)).collect();
        got.sort();
        assert_eq!(
            got,
            [("docker:a".into(), Some(5), true), ("docker:b".into(), Some(7), true), ("docker:c".into(), Some(9), true)],
            "sizes are Docker's, nothing dropped or refused"
        );
        let mut sized = sink.sized.lock().unwrap().clone();
        sized.sort();
        assert_eq!(sized, [("docker:a".to_string(), 5), ("docker:b".to_string(), 7), ("docker:c".to_string(), 9)]);
    }
}
