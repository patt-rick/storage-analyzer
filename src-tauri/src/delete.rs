//! Permanent folder delete. `std::fs::remove_dir_all` on Windows removes links
//! as links (never follows a junction or symlink) and resists path swaps.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::CleanOutcome;
use crate::platform;
use crate::size;

pub fn delete_tree(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Delete `path`, just measured at `before` bytes, and say what was freed.
/// The caller has run every safety check immediately before.
#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
pub fn delete_counted(path: &Path, before: u64) -> CleanOutcome {
    match delete_tree(path) {
        Ok(()) => CleanOutcome::Freed { bytes: before },
        // Reported an error but the folder is gone (e.g. a late error on the
        // top folder after its contents went): everything was freed.
        Err(_) if fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) => {
            CleanOutcome::Freed { bytes: before }
        }
        Err(e) => {
            let remaining = size::measure_alone(path).map_or(before, |m| m.bytes);
            if remaining < before {
                CleanOutcome::Partial { freed: before - remaining, reason: e.to_string() }
            } else {
                CleanOutcome::Failed { reason: e.to_string() }
            }
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
static ASIDE: AtomicU64 = AtomicU64::new(0);

/// Delete a cache folder its tool would trust even half-deleted (Cargo's
/// `.cargo-ok`, Gradle's layout): move it aside in one rename, then delete the
/// moved copy. If something inside is in use, the rename fails and nothing is
/// touched. A delete that stops part-way leaves only the moved-aside copy,
/// never a half-emptied cache at the tool's path.
#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
pub fn delete_moved_aside(path: &Path, before: u64) -> CleanOutcome {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return CleanOutcome::Skipped { reason: "Not a folder Sweep can move".into() };
    };
    let mut aside_name = name.to_os_string();
    aside_name.push(format!(".sweep-deleting-{}-{}", std::process::id(), ASIDE.fetch_add(1, Ordering::Relaxed)));
    let aside = parent.join(aside_name);
    if let Err(e) = fs::rename(path, &aside) {
        return CleanOutcome::Skipped { reason: format!("In use; close the program using it and try again ({e})") };
    }
    // The rename moved whatever sat at `path`. A link swapped in after the
    // last check moves as a link: put it back, touch nothing.
    match platform::is_reparse(&aside) {
        Ok(false) => {}
        _ => {
            let _ = fs::rename(&aside, path);
            return CleanOutcome::Skipped { reason: "Moved or replaced since the scan".into() };
        }
    }
    match delete_counted(&aside, before) {
        CleanOutcome::Partial { freed, reason } => CleanOutcome::Partial {
            freed,
            reason: format!("{reason}; the rest is in {}", aside.display()),
        },
        CleanOutcome::Failed { reason } => CleanOutcome::Failed {
            reason: format!("{reason}; the folder is now {}", aside.display()),
        },
        done => done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{junction, tmp, write};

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

    #[test]
    fn delete_counted_reports_freed_and_treats_gone_as_freed() {
        let (_t, root) = tmp();
        let c = root.join("cache");
        write(&c.join("a.bin"), 10);
        assert_eq!(delete_counted(&c, 4096), CleanOutcome::Freed { bytes: 4096 });
        assert!(!c.exists());
        assert_eq!(delete_counted(&c, 7), CleanOutcome::Freed { bytes: 7 }, "already gone");
    }

    #[test]
    fn delete_moved_aside_leaves_nothing_behind() {
        let (_t, root) = tmp();
        let c = root.join("cache");
        write(&c.join("a").join("b.bin"), 10);
        write(&root.join("sibling").join("keep.txt"), 10);
        assert_eq!(delete_moved_aside(&c, 99), CleanOutcome::Freed { bytes: 99 });
        let left: Vec<_> = fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("sibling")]);
    }

    #[test]
    fn a_folder_in_use_is_never_left_half_deleted_at_its_path() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_t, root) = tmp();
        let c = root.join("src");
        write(&c.join("a").join("one.rs"), 10);
        write(&c.join("b").join("two.rs"), 10);
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(c.join("b").join("two.rs")).unwrap();
        let out = delete_moved_aside(&c, 20);
        drop(held);
        if c.exists() {
            // The rename was refused: nothing was touched.
            assert!(matches!(out, CleanOutcome::Skipped { .. }), "{out:?}");
            assert!(c.join("a").join("one.rs").exists());
        } else {
            // Moved aside, then stopped at the held file: the cache path is
            // simply missing, never half-emptied.
            assert!(matches!(out, CleanOutcome::Partial { .. } | CleanOutcome::Failed { .. }), "{out:?}");
        }
    }

    #[test]
    fn a_link_swapped_in_is_put_back_and_skipped() {
        let (_t, root) = tmp();
        write(&root.join("precious").join("keep.txt"), 10);
        junction(&root.join("cache"), &root.join("precious"));
        let out = delete_moved_aside(&root.join("cache"), 1);
        assert!(matches!(out, CleanOutcome::Skipped { .. }), "{out:?}");
        assert!(crate::platform::is_reparse(&root.join("cache")).unwrap(), "link put back");
        assert!(root.join("precious").join("keep.txt").exists());
    }
}
