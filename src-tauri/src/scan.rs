//! Parallel recursive scanner: builds a nested FileNode tree with bottom-up
//! sizes. Symlinks/junctions are not followed. Inaccessible dirs are skipped
//! and counted. Progress is tracked via lock-free atomics.

use std::fs::DirEntry;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use rayon::prelude::*;

use crate::exclude::Excluder;
use crate::model::FileNode;

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub inaccessible: AtomicU64,
    pub excluded: AtomicU64,
    /// Set to stop the walk: folders not yet entered are left empty (the
    /// window closed, or a newer scan started).
    pub cancel: AtomicBool,
}

/// Build the tree rooted at `path`. Returns None if `path` itself can't be
/// stat-ed or is a symlink.
///
/// The root must be stat-ed directly; everything below it is reached through
/// `read_dir`, whose `DirEntry`s already carry file type and size (cached by the
/// OS directory enumeration on Windows), so we never re-`stat` per entry.
///
/// `excluder` skips matching entries *beneath* the root; the root itself is
/// always scanned (the user chose it explicitly).
pub fn build_tree(path: &Path, excluder: &Excluder, progress: &Progress) -> Option<FileNode> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let ft = meta.file_type();

    if ft.is_symlink() {
        return None; // never follow symlinks/junctions
    }

    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());

    if ft.is_file() {
        let size = meta.len();
        progress.files.fetch_add(1, Ordering::Relaxed);
        progress.bytes.fetch_add(size, Ordering::Relaxed);
        return Some(FileNode {
            name,
            size,
            is_dir: false,
            children: vec![],
        });
    }

    if ft.is_dir() {
        return Some(build_dir(path, name, excluder, progress));
    }

    None
}

/// Build a directory node from its path, reusing `read_dir` entry metadata.
fn build_dir(path: &Path, name: String, excluder: &Excluder, progress: &Progress) -> FileNode {
    if progress.cancel.load(Ordering::Relaxed) {
        return FileNode { name, size: 0, is_dir: true, children: vec![] };
    }
    let entries: Vec<DirEntry> = match std::fs::read_dir(path) {
        Ok(rd) => rd.filter_map(|e| e.ok()).collect(),
        Err(_) => {
            progress.inaccessible.fetch_add(1, Ordering::Relaxed);
            return FileNode {
                name,
                size: 0,
                is_dir: true,
                children: vec![],
            };
        }
    };

    let mut children: Vec<FileNode> = entries
        .par_iter()
        .filter_map(|e| node_from_entry(e, excluder, progress))
        .collect();

    children.sort_unstable_by_key(|x| std::cmp::Reverse(x.size));
    let size = children.iter().map(|c| c.size).sum();

    // Batch progress for this directory's *direct* files into a single atomic
    // update each (nested files are counted by their own `build_dir`), turning
    // O(files) atomic ops into O(directories).
    let mut direct_files = 0u64;
    let mut direct_bytes = 0u64;
    for c in &children {
        if !c.is_dir {
            direct_files += 1;
            direct_bytes += c.size;
        }
    }
    if direct_files > 0 {
        progress.files.fetch_add(direct_files, Ordering::Relaxed);
        progress.bytes.fetch_add(direct_bytes, Ordering::Relaxed);
    }

    FileNode {
        name,
        size,
        is_dir: true,
        children,
    }
}

/// Build a node from a `read_dir` entry, using its cached type/metadata.
fn node_from_entry(entry: &DirEntry, excluder: &Excluder, progress: &Progress) -> Option<FileNode> {
    // Stopped: a folder with very many files stops mid-listing too.
    if progress.cancel.load(Ordering::Relaxed) {
        return None;
    }
    let ft = entry.file_type().ok()?;
    if ft.is_symlink() {
        return None; // never follow symlinks/junctions
    }
    let name = entry.file_name().to_string_lossy().into_owned();

    if excluder.matches(&name) {
        progress.excluded.fetch_add(1, Ordering::Relaxed);
        return None;
    }

    if ft.is_dir() {
        return Some(build_dir(&entry.path(), name, excluder, progress));
    }
    if ft.is_file() {
        // `DirEntry::metadata` does not traverse symlinks and is served from the
        // enumeration cache on Windows (no extra syscall). Progress is added in
        // bulk by the parent `build_dir`, not here.
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        return Some(FileNode {
            name,
            size,
            is_dir: false,
            children: vec![],
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path, bytes: usize) {
        fs::write(path, vec![0u8; bytes]).unwrap();
    }

    #[test]
    fn aggregates_sizes_bottom_up_and_sorts() {
        let dir = std::env::temp_dir().join("sa_test_agg");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        write(&dir.join("a.txt"), 100);
        write(&dir.join("sub").join("b.txt"), 300);
        write(&dir.join("sub").join("c.txt"), 50);

        let progress = Progress::default();
        let tree = build_tree(&dir, &Excluder::default(), &progress).unwrap();

        assert!(tree.is_dir);
        assert_eq!(tree.size, 450); // 100 + 300 + 50
                                    // children sorted largest-first: "sub" (350) before "a.txt" (100)
        assert_eq!(tree.children[0].name, "sub");
        assert_eq!(tree.children[0].size, 350);
        assert_eq!(tree.children[1].name, "a.txt");
        assert_eq!(progress.files.load(Ordering::Relaxed), 3);
        assert_eq!(progress.bytes.load(Ordering::Relaxed), 450);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancelled_walk_enters_no_folder() {
        let dir = std::env::temp_dir().join("sa_test_cancel");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        write(&dir.join("sub").join("b.txt"), 300);
        let progress = Progress::default();
        progress.cancel.store(true, Ordering::Relaxed);
        let tree = build_tree(&dir, &Excluder::default(), &progress).unwrap();
        assert!(tree.children.is_empty());
        assert_eq!(progress.files.load(Ordering::Relaxed), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_file_root() {
        let dir = std::env::temp_dir().join("sa_test_file");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("only.bin");
        write(&f, 42);

        let progress = Progress::default();
        let tree = build_tree(&f, &Excluder::default(), &progress).unwrap();
        assert!(!tree.is_dir);
        assert_eq!(tree.size, 42);
        assert!(tree.children.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn excludes_matching_entries() {
        let dir = std::env::temp_dir().join("sa_test_exclude");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("node_modules")).unwrap();
        write(&dir.join("keep.txt"), 100);
        write(&dir.join("scratch.tmp"), 70);
        write(&dir.join("node_modules").join("dep.js"), 500);

        let progress = Progress::default();
        let excluder = Excluder::new(&["node_modules".into(), "*.tmp".into()]);
        let tree = build_tree(&dir, &excluder, &progress).unwrap();

        // Only keep.txt survives; node_modules and scratch.tmp are skipped.
        assert_eq!(tree.size, 100);
        assert_eq!(tree.children.len(), 1);
        assert_eq!(tree.children[0].name, "keep.txt");
        assert_eq!(progress.excluded.load(Ordering::Relaxed), 2);
        assert_eq!(progress.files.load(Ordering::Relaxed), 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
