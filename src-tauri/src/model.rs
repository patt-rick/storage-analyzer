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
}

/// One thing Sweep could delete. `id` is the path for a project folder, `cache:<key>` for a cache (`path` is always the folder).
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
    fn a_step1_scan_file_still_loads() {
        let json = r#"{"scanId":"s","startedAt":1,"finishedAt":2,"candidates":[{"id":"C:\\p\\node_modules","kind":"projectFolder","path":"C:\\p\\node_modules","folder":"node_modules","project":"C:\\p","size":10,"badge":"clean","lastTouched":1,"eligible":true,"reason":null,"note":null,"preTicked":true,"tickReason":null,"canonical":"C:\\p\\node_modules"}],"skippedDirs":0,"cancelled":false}"#;
        let r: ScanResult = serde_json::from_str(json).unwrap();
        assert_eq!(r.candidates[0].kind, CandidateKind::ProjectFolder);
        assert_eq!(r.candidates[0].badge, GitBadge::Clean);
    }
}
