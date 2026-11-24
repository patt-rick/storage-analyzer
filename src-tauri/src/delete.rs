//! Permanent folder delete. `std::fs::remove_dir_all` on Windows removes links
//! as links (never follows a junction or symlink) and resists path swaps.

use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use crate::platform::{ATTR_READONLY, ATTR_REPARSE_POINT};

pub fn delete_tree(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(first) => {
            clear_readonly(path);
            match fs::remove_dir_all(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(_) => Err(first),
            }
        }
    }
}

/// Clear read-only on everything under `dir`, never crossing a link.
#[allow(clippy::permissions_set_readonly_false)]
fn clear_readonly(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.filter_map(Result::ok) {
        let p = e.path();
        let Ok(md) = fs::symlink_metadata(&p) else { continue };
        let attrs = md.file_attributes();
        if attrs & ATTR_REPARSE_POINT != 0 {
            continue;
        }
        if attrs & ATTR_READONLY != 0 {
            let mut perm = md.permissions();
            perm.set_readonly(false);
            let _ = fs::set_permissions(&p, perm);
        }
        if md.is_dir() {
            clear_readonly(&p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{junction, write};

    #[test]
    fn deletes_tree() {
        let t = tempfile::tempdir().unwrap();
        let c = t.path().join("node_modules");
        write(&c.join("a/b/c.js"), 100);
        delete_tree(&c).unwrap();
        assert!(!c.exists());
    }

    #[test]
    fn junction_inside_is_removed_but_target_survives() {
        let t = tempfile::tempdir().unwrap();
        let keep = t.path().join("source/precious.txt");
        write(&keep, 100);
        let c = t.path().join("node_modules");
        write(&c.join("a.js"), 10);
        junction(&c.join("linked-pkg"), &t.path().join("source"));
        delete_tree(&c).unwrap();
        assert!(!c.exists());
        assert!(keep.exists(), "junction target must not be touched");
    }

    #[test]
    fn read_only_files_are_deleted() {
        let t = tempfile::tempdir().unwrap();
        let c = t.path().join("target");
        let f = c.join("ro.bin");
        write(&f, 10);
        let mut p = fs::metadata(&f).unwrap().permissions();
        p.set_readonly(true);
        fs::set_permissions(&f, p).unwrap();
        delete_tree(&c).unwrap();
        assert!(!c.exists());
    }

    #[test]
    fn missing_folder_is_fine() {
        let t = tempfile::tempdir().unwrap();
        delete_tree(&t.path().join("gone")).unwrap();
    }
}
