use serde::{Deserialize, Serialize};

/// Nested size tree. `size` is bytes; for dirs it is the bottom-up sum.
#[derive(Debug, Clone, Serialize)]
pub struct FileNode {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    pub children: Vec<FileNode>,
}

/// A child row returned to the frontend (carries absolute path).
#[derive(Debug, Clone, Serialize)]
pub struct NodeView {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    pub child_count: usize,
}

/// A single file row (largest-files list).
#[derive(Debug, Clone, Serialize)]
pub struct FileView {
    pub name: String,
    pub path: String,
    pub size: u64,
}

/// Usage grouped by category.
#[derive(Debug, Clone, Serialize)]
pub struct CategoryUsage {
    pub category: String,
    pub bytes: u64,
    pub count: u64,
}

/// A treemap rectangle source (direct child of the viewed folder).
#[derive(Debug, Clone, Serialize)]
pub struct TreemapItem {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
}

/// Result of a scan.
#[derive(Debug, Clone, Serialize)]
pub struct ScanSummary {
    pub root_path: String,
    pub total_bytes: u64,
    pub item_count: u64,
    pub inaccessible: u64,
    pub excluded: u64,
    pub drive_total: u64,
    pub drive_free: u64,
}

use crate::git::GitBadge;

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CandidateKind {
    ProjectFolder,
    /// A tool's global cache at a fixed location (`sources::caches`).
    Cache,
    /// Docker data on the local engine (`sources::docker`): no folder.
    Docker,
    /// Emulators, unused system images, old build-tools (`sources::android`).
    Android,
}

impl CandidateKind {
    /// Is the candidate a folder on disk (walked, sized, de-duplicated by
    /// folder)? Docker rows are sized from Docker's own figures.
    pub fn has_folder(self) -> bool {
        self != CandidateKind::Docker
    }
}

/// One image or container a Docker row stands for, as the dialog shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerItem {
    /// Full image id (`sha256:…`) or container id.
    pub id: String,
    /// Image tags (a dangling image: its short id), or the container's name.
    pub labels: Vec<String>,
}

/// A Docker row's engine, and exactly what the confirm dialog showed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerRef {
    /// The context every command is pinned to, and its endpoint at scan time.
    pub context: String,
    pub endpoint: String,
    /// What the clean may remove (none for the build cache).
    pub items: Vec<DockerItem>,
}

/// One thing Sweep could delete. `id` is the path for a project folder, `cache:<key>` for a cache (`path` is the folder),
/// `docker:<what>` for Docker data (`path` is a label, `canonical` empty: no folder).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub id: String,
    pub kind: CandidateKind,
    pub path: String,
    /// Folder name, e.g. `node_modules`.
    pub folder: String,
    /// The project folder containing it.
    pub project: String,
    pub size: Option<u64>,
    pub badge: GitBadge,
    pub last_touched: Option<i64>,
    pub eligible: bool,
    /// Why it isn't eligible.
    pub reason: Option<String>,
    /// Extra information (e.g. pnpm sharing).
    pub note: Option<String>,
    pub pre_ticked: bool,
    /// Why an eligible item was not pre-ticked (shown on the row).
    pub tick_reason: Option<String>,
    /// Canonical path at scan time; a mismatch at delete time skips the item.
    pub canonical: String,
    /// Docker rows only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker: Option<DockerRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub scan_id: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub candidates: Vec<Candidate>,
    pub skipped_dirs: u64,
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum CleanOutcome {
    /// `bytes` is this item measured alone: a file hard-linked into several
    /// cleaned items counts in each, so a sum over items may overstate.
    Freed { bytes: u64 },
    Partial { freed: u64, reason: String },
    /// Moved to the Recycle Bin (Recycle Bin mode): restorable, and no disk
    /// space is freed until the bin is emptied.
    Recycled { bytes: u64 },
    /// Part went to the Recycle Bin (`bytes`), the rest stayed (`reason`).
    PartlyRecycled { bytes: u64, reason: String },
    Failed { reason: String },
    Skipped { reason: String },
    /// `note`: what the size doesn't tell (a pnpm prune frees less).
    DryRun {
        bytes: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanItemResult {
    pub id: String,
    pub outcome: CleanOutcome,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_badges_serialize_for_the_ui() {
        assert_eq!(serde_json::to_string(&CandidateKind::Cache).unwrap(), "\"cache\"");
        assert_eq!(serde_json::to_string(&CandidateKind::ProjectFolder).unwrap(), "\"projectFolder\"");
        assert_eq!(serde_json::to_string(&GitBadge::NotApplicable).unwrap(), "\"notApplicable\"");
    }

    #[test]
    fn recycled_serializes_for_the_ui_and_history() {
        let json = serde_json::to_string(&CleanOutcome::Recycled { bytes: 5 }).unwrap();
        assert_eq!(json, r#"{"status":"recycled","bytes":5}"#);
    }

    #[test]
    fn the_docker_kind_serializes_and_has_no_folder() {
        assert_eq!(serde_json::to_string(&CandidateKind::Docker).unwrap(), "\"docker\"");
        assert_eq!(serde_json::to_string(&CandidateKind::Android).unwrap(), "\"android\"");
        assert!(CandidateKind::Android.has_folder());
        assert!(!CandidateKind::Docker.has_folder());
        assert!(CandidateKind::ProjectFolder.has_folder() && CandidateKind::Cache.has_folder());
    }

    #[test]
    fn docker_details_are_written_only_for_docker_rows() {
        let json = r#"{"scanId":"s","startedAt":1,"finishedAt":2,"candidates":[{"id":"C:\\p\\node_modules","kind":"projectFolder","path":"C:\\p\\node_modules","folder":"node_modules","project":"C:\\p","size":10,"badge":"clean","lastTouched":1,"eligible":true,"reason":null,"note":null,"preTicked":true,"tickReason":null,"canonical":"C:\\p\\node_modules"}],"skippedDirs":0,"cancelled":false}"#;
        let r: ScanResult = serde_json::from_str(json).unwrap();
        assert_eq!(r.candidates[0].docker, None);
        let back = serde_json::to_string(&r.candidates[0]).unwrap();
        assert!(!back.contains("docker"), "{back}");
        let mut c = r.candidates[0].clone();
        c.docker = Some(DockerRef {
            context: "desktop-linux".into(),
            endpoint: "npipe:////./pipe/x".into(),
            items: vec![DockerItem { id: "a".into(), labels: vec!["node:24".into()] }],
        });
        let json = serde_json::to_string(&c).unwrap();
        assert!(
            json.contains(r#""docker":{"context":"desktop-linux","endpoint":"npipe:////./pipe/x","items":[{"id":"a","labels":["node:24"]}]}"#),
            "{json}"
        );
    }

    #[test]
    fn a_step1_scan_file_still_loads() {
        let json = r#"{"scanId":"s","startedAt":1,"finishedAt":2,"candidates":[{"id":"C:\\p\\node_modules","kind":"projectFolder","path":"C:\\p\\node_modules","folder":"node_modules","project":"C:\\p","size":10,"badge":"clean","lastTouched":1,"eligible":true,"reason":null,"note":null,"preTicked":true,"tickReason":null,"canonical":"C:\\p\\node_modules"}],"skippedDirs":0,"cancelled":false}"#;
        let r: ScanResult = serde_json::from_str(json).unwrap();
        assert_eq!(r.candidates[0].kind, CandidateKind::ProjectFolder);
        assert_eq!(r.candidates[0].badge, GitBadge::Clean);
    }
}
