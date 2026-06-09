use serde::Serialize;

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
