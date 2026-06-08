//! Pure read queries over a scanned FileNode tree.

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
pub fn largest_files(node: &FileNode, node_path: &Path, limit: usize) -> Vec<FileView> {
    let mut acc: Vec<FileView> = Vec::new();
    collect_files(node, node_path, &mut acc);
    acc.sort_unstable_by(|a, b| b.size.cmp(&a.size));
    acc.truncate(limit);
    acc
}

fn collect_files(node: &FileNode, path: &Path, acc: &mut Vec<FileView>) {
    if node.is_dir {
        for c in &node.children {
            collect_files(c, &path.join(&c.name), acc);
        }
    } else {
        acc.push(FileView {
            name: node.name.clone(),
            path: path.to_string_lossy().into_owned(),
            size: node.size,
        });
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
    out.sort_unstable_by(|a, b| b.bytes.cmp(&a.bytes));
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
