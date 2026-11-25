//! Where candidates come from. Each source finds its own candidates, says
//! what a fresh measurement rules out, and re-checks and cleans its own items.
pub mod android;
pub mod caches;
pub mod docker;
pub mod project;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::git::GitCache;
use crate::model::{Candidate, CandidateKind, CleanOutcome};
use crate::size::Measured;
use crate::store::Settings;
use project::{SkipSet, WalkStats};

/// What every source gets during a scan.
pub struct ScanCtx<'a> {
    pub now: i64,
    pub age_days: u32,
    pub cancel: &'a AtomicBool,
    /// Folders that couldn't be read while looking (shown in the footer).
    pub stats: &'a WalkStats,
}

pub trait Source: Send + Sync {
    /// The kind of candidate this source finds and cleans (one source per kind).
    fn kind(&self) -> CandidateKind;
    /// Report each candidate to `found`: eligibility assessed, size unknown,
    /// tick decided as far as it can be without a size. Never fails as a
    /// whole: a problem becomes a refused row or a skipped-folder count.
    fn detect(&self, ctx: &ScanCtx, found: &(dyn Fn(Candidate) + Sync));
    /// After sizing (`c.size` is set): may set a note, and re-decide the tick
    /// if it depends on the size (caches). Returns a reason if the
    /// measurement rules the candidate out (a repository inside, an
    /// unreadable subfolder); the caller then refuses it.
    fn after_measure(&self, c: &mut Candidate, m: &Measured, now: i64, age_days: u32) -> Option<&'static str>;
    /// Is this (stored) candidate excluded by the user's current settings?
    fn excluded_now(&self, c: &Candidate) -> bool;
    /// Re-run every check and clean one eligible candidate of this kind.
    fn clean(&self, c: &Candidate, dry_run: bool) -> CleanOutcome;
}

pub type Sources = Vec<Box<dyn Source>>;

/// Builds the sources from the settings as they are *now*, sharing the
/// clean's one git cache. A clean calls it once per item, so exclusions
/// added mid-clean apply. `Err` = settings unreadable: the item is skipped.
pub type SourcesNow<'a> = dyn Fn(&Arc<GitCache>) -> Result<Sources, String> + Sync + 'a;

/// May items of this kind be cleaned alongside each other? Project folders
/// only; everything else (tool commands) runs one at a time, after them.
pub fn cleans_in_parallel(kind: CandidateKind) -> bool {
    kind == CandidateKind::ProjectFolder
}

/// Order of the one-at-a-time items (stable): caches as given, then Docker:
/// stopped containers, images, the build cache (spec: containers first).
pub fn clean_rank(c: &Candidate) -> u8 {
    match c.kind {
        CandidateKind::Docker => docker::clean_rank(&c.id),
        _ => 0,
    }
}

pub fn source_for(sources: &[Box<dyn Source>], kind: CandidateKind) -> Option<&dyn Source> {
    sources.iter().find(|s| s.kind() == kind).map(|s| s.as_ref())
}

/// The sources for a real scan or clean, from the user's settings. Caches
/// Docker and Android are checked whatever the roots are. `git` is shared by every build
/// during one clean (`Arc::default()` for a scan).
pub fn standard(settings: &Settings, git: Arc<GitCache>) -> Sources {
    standard_with(settings, git, crate::delete::Mode::Permanent)
}

/// `standard`, deleting or recycling what Sweep deletes itself (`mode`).
pub fn standard_with(settings: &Settings, git: Arc<GitCache>, mode: crate::delete::Mode) -> Sources {
    let srcs: Sources = vec![
        Box::new(
            project::ProjectSource::new(
                settings.roots.iter().map(PathBuf::from).collect(),
                SkipSet::standard(&settings.path_exclusions, &settings.name_exclusions),
                git,
            )
            .with_mode(mode),
        ),
        Box::new(caches::CacheSource::standard(settings).with_mode(mode)),
        Box::new(docker::DockerSource::standard()),
        Box::new(android::AndroidSource::standard(settings).with_mode(mode)),
    ];
    debug_assert!(one_source_per_kind(&srcs), "every kind needs exactly one source");
    srcs
}

/// Is every kind owned by exactly one source? `source_for` picks the first
/// match, so a second owner would never be asked; a kind with none is refused.
fn one_source_per_kind(srcs: &Sources) -> bool {
    // Exhaustive: a new kind fails to compile here until it is listed below.
    match CandidateKind::ProjectFolder {
        CandidateKind::ProjectFolder | CandidateKind::Cache | CandidateKind::Docker | CandidateKind::Android => {}
    }
    [CandidateKind::ProjectFolder, CandidateKind::Cache, CandidateKind::Docker, CandidateKind::Android]
        .into_iter()
        .all(|k| srcs.iter().filter(|s| s.kind() == k).count() == 1)
}

/// Project folders only, for tests.
#[cfg(test)]
pub fn projects_only(roots: Vec<PathBuf>, skip: SkipSet) -> Sources {
    vec![Box::new(project::ProjectSource::new(roots, skip, Arc::default()))]
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::sync::Mutex;

    /// Reports fixed candidates; cleaning records the id and frees nothing.
    pub struct FakeSource {
        pub kind: CandidateKind,
        pub items: Vec<Candidate>,
        pub cleaned: Mutex<Vec<String>>,
    }

    impl FakeSource {
        pub fn new(kind: CandidateKind, items: Vec<Candidate>) -> Self {
            FakeSource { kind, items, cleaned: Mutex::new(Vec::new()) }
        }
    }

    impl Source for FakeSource {
        fn kind(&self) -> CandidateKind {
            self.kind
        }
        fn detect(&self, _: &ScanCtx, found: &(dyn Fn(Candidate) + Sync)) {
            for c in &self.items {
                found(c.clone());
            }
        }
        fn after_measure(&self, _: &mut Candidate, _: &Measured, _: i64, _: u32) -> Option<&'static str> {
            None
        }
        fn excluded_now(&self, _: &Candidate) -> bool {
            false
        }
        fn clean(&self, c: &Candidate, _: bool) -> CleanOutcome {
            self.cleaned.lock().unwrap().push(c.id.clone());
            CleanOutcome::Freed { bytes: 0 }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_exactly_one_standard_source() {
        let srcs = standard(&Settings::default(), Arc::default());
        assert!(one_source_per_kind(&srcs));
        let mut two = projects_only(vec![], SkipSet::user_only(&[], &[]));
        two.push(Box::new(fake::FakeSource::new(CandidateKind::ProjectFolder, vec![])));
        assert!(!one_source_per_kind(&two), "a kind owned twice");
        assert!(!one_source_per_kind(&projects_only(vec![], SkipSet::user_only(&[], &[]))), "a kind owned by none");
    }
}
