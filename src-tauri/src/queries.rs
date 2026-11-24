//! Pure read queries over a scanned FileNode tree.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::path::{Path, PathBuf};

use crate::categories::categorize;
use crate::model::{CategoryUsage, FileNode, FileView, NodeView, TreemapItem};

/// Descend from `root` (located at `root_path`) to the node at `target`.
/// Returns the node and its absolute path. `target == root_path` returns root.
pub fn find_node<'a>(
    root: &'a FileNode,
    root_path: &Path,
    target: &Path,
) -> Option<(&'a FileNode, PathBuf)> {
    let rel = target.strip_prefix(root_path).ok()?;
    let mut node = root;
    let mut path = root_path.to_path_buf();
    for comp in rel.components() {
        let name = comp.as_os_str().to_string_lossy();
        let next = node.children.iter().find(|c| c.name == name)?;
        node = next;
        path.push(comp);
    }
    Some((node, path))
}

/// Direct children of `node`, largest-first, as NodeView rows.
pub fn children_of(node: &FileNode, node_path: &Path) -> Vec<NodeView> {
    node.children
        .iter()
        .map(|c| NodeView {
            name: c.name.clone(),
            path: node_path.join(&c.name).to_string_lossy().into_owned(),
            size: c.size,
            is_dir: c.is_dir,
            child_count: c.children.len(),
        })
        .collect()
}

/// Treemap rectangles for `node` (its direct children).
pub fn treemap_of(node: &FileNode, node_path: &Path) -> Vec<TreemapItem> {
    node.children
        .iter()
        .map(|c| TreemapItem {
            name: c.name.clone(),
            path: node_path.join(&c.name).to_string_lossy().into_owned(),
            size: c.size,
            is_dir: c.is_dir,
        })
        .collect()
}

/// Top-`limit` largest files anywhere under `node`.
///
/// Keeps only a bounded min-heap of the `limit` largest seen so far (O(n log
/// limit) time, O(limit) space) instead of materializing every file, and reuses
/// one `PathBuf` across the walk so only the qualifying files pay a string
/// allocation.
pub fn largest_files(node: &FileNode, node_path: &Path, limit: usize) -> Vec<FileView> {
    if limit == 0 {
        return Vec::new();
    }
    let mut heap: BinaryHeap<Reverse<HeapItem>> = BinaryHeap::with_capacity(limit + 1);
    let mut path = node_path.to_path_buf();
    collect_into_heap(node, &mut path, limit, &mut heap);

    let mut out: Vec<FileView> = heap
        .into_iter()
        .map(|Reverse(h)| FileView {
            name: h.name,
            path: h.path,
            size: h.size,
        })
        .collect();
    out.sort_unstable_by_key(|x| std::cmp::Reverse(x.size));
    out
}

/// Heap payload. Ordered by size only (ties broken by path for determinism).
struct HeapItem {
    size: u64,
    name: String,
    path: String,
}
impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.size == other.size && self.path == other.path
    }
}
impl Eq for HeapItem {}
impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.size
            .cmp(&other.size)
            .then_with(|| self.path.cmp(&other.path))
    }
}

fn collect_into_heap(
    node: &FileNode,
    path: &mut PathBuf,
    limit: usize,
    heap: &mut BinaryHeap<Reverse<HeapItem>>,
) {
    if node.is_dir {
        for c in &node.children {
            path.push(&c.name);
            collect_into_heap(c, path, limit, heap);
            path.pop();
        }
    } else {
        // `path` already includes this file's name (pushed by the parent).
        let smallest_kept = heap.peek().map(|Reverse(h)| h.size);
        let qualifies = heap.len() < limit || Some(node.size) > smallest_kept;
        if qualifies {
            if heap.len() == limit {
                heap.pop();
            }
            heap.push(Reverse(HeapItem {
                size: node.size,
                name: node.name.clone(),
                path: path.to_string_lossy().into_owned(),
            }));
        }
    }
}

/// Usage grouped by category, largest-first.
pub fn type_breakdown(node: &FileNode) -> Vec<CategoryUsage> {
    use std::collections::HashMap;
    let mut map: HashMap<&'static str, (u64, u64)> = HashMap::new();
    accumulate(node, &mut map);
    let mut out: Vec<CategoryUsage> = map
        .into_iter()
        .map(|(category, (bytes, count))| CategoryUsage {
            category: category.to_string(),
            bytes,
            count,
        })
        .collect();
    out.sort_unstable_by_key(|x| std::cmp::Reverse(x.bytes));
    out
}

fn accumulate(node: &FileNode, map: &mut std::collections::HashMap<&'static str, (u64, u64)>) {
    if node.is_dir {
        for c in &node.children {
            accumulate(c, map);
        }
    } else {
        let ext = Path::new(&node.name)
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default();
        let cat = categorize(&ext);
        let entry = map.entry(cat).or_insert((0, 0));
        entry.0 += node.size;
        entry.1 += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64) -> FileNode {
        FileNode {
            name: name.into(),
            size,
            is_dir: false,
            children: vec![],
        }
    }
    fn dir(name: &str, children: Vec<FileNode>) -> FileNode {
        let size = children.iter().map(|c| c.size).sum();
        FileNode {
            name: name.into(),
            size,
            is_dir: true,
            children,
        }
    }

    fn fixture() -> FileNode {
        dir(
            "root",
            vec![
                file("movie.mp4", 1000),
                dir("docs", vec![file("a.pdf", 200), file("b.pdf", 50)]),
                file("song.mp3", 300),
            ],
        )
    }

    #[test]
    fn largest_files_returns_top_n_sorted() {
        let root = fixture();
        let got = largest_files(&root, Path::new("C:/root"), 2);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].name, "movie.mp4");
        assert_eq!(got[0].size, 1000);
        assert_eq!(got[1].name, "song.mp3");
        assert!(got[0].path.replace('\\', "/").ends_with("root/movie.mp4"));
    }

    #[test]
    fn largest_files_limit_exceeds_count_returns_all_sorted() {
        let root = fixture();
        let got = largest_files(&root, Path::new("C:/root"), 100);
        // 4 files total: movie.mp4, song.mp3, a.pdf, b.pdf
        assert_eq!(got.len(), 4);
        let sizes: Vec<u64> = got.iter().map(|f| f.size).collect();
        assert_eq!(sizes, vec![1000, 300, 200, 50]);
    }

    #[test]
    fn largest_files_zero_limit_is_empty() {
        let root = fixture();
        assert!(largest_files(&root, Path::new("C:/root"), 0).is_empty());
    }

    #[test]
    fn type_breakdown_groups_by_category() {
        let root = fixture();
        let got = type_breakdown(&root);
        let video = got.iter().find(|c| c.category == "Video").unwrap();
        let docs = got.iter().find(|c| c.category == "Documents").unwrap();
        assert_eq!(video.bytes, 1000);
        assert_eq!(video.count, 1);
        assert_eq!(docs.bytes, 250);
        assert_eq!(docs.count, 2);
        // sorted largest-first
        assert_eq!(got[0].category, "Video");
    }

    #[test]
    fn find_node_descends_by_name() {
        let root = fixture();
        let (node, path) =
            find_node(&root, Path::new("C:/root"), Path::new("C:/root/docs")).unwrap();
        assert_eq!(node.name, "docs");
        assert_eq!(node.children.len(), 2);
        assert!(path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("root/docs"));
    }
}
