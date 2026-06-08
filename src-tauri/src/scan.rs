//! Parallel recursive scanner: builds a nested FileNode tree with bottom-up
//! sizes. Symlinks/junctions are not followed. Inaccessible dirs are skipped
//! and counted. Progress is tracked via lock-free atomics.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;

use crate::model::FileNode;

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub inaccessible: AtomicU64,
}

/// Build the tree rooted at `path`. Returns None if `path` itself can't be
/// stat-ed or is a symlink.
pub fn build_tree(path: &Path, progress: &Progress) -> Option<FileNode> {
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
        let entries: Vec<std::path::PathBuf> = match std::fs::read_dir(path) {
            Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.path()).collect(),
            Err(_) => {
                progress.inaccessible.fetch_add(1, Ordering::Relaxed);
                return Some(FileNode {
                    name,
                    size: 0,
                    is_dir: true,
                    children: vec![],
                });
            }
        };

        let mut children: Vec<FileNode> = entries
            .par_iter()
            .filter_map(|child| build_tree(child, progress))
            .collect();

        children.sort_unstable_by(|a, b| b.size.cmp(&a.size));
        let size = children.iter().map(|c| c.size).sum();
        return Some(FileNode {
            name,
            size,
            is_dir: true,
            children,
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
        let tree = build_tree(&dir, &progress).unwrap();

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
    fn single_file_root() {
        let dir = std::env::temp_dir().join("sa_test_file");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("only.bin");
        write(&f, 42);

        let progress = Progress::default();
        let tree = build_tree(&f, &progress).unwrap();
        assert!(!tree.is_dir);
        assert_eq!(tree.size, 42);
        assert!(tree.children.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
