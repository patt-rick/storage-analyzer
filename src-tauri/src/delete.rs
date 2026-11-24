//! Permanent folder delete. `std::fs::remove_dir_all` on Windows removes links
//! as links (never follows a junction or symlink) and resists path swaps.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::CleanOutcome;
use crate::platform;
use crate::safety;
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

static ASIDE: AtomicU64 = AtomicU64::new(0);

/// A free sibling name to move `name` aside to:
/// `<name>.sweep-deleting-<pid>-<stamp>-<n>`. The timestamp keeps names from
/// an earlier run (same pid after a reboot) apart; the counter moves past any
/// name already taken, so an existing entry is never replaced. A name whose
/// presence can't be read counts as taken. `None` if no free name is found.
fn aside_path(parent: &Path, name: &OsStr, stamp: u64, counter: &AtomicU64) -> Option<PathBuf> {
    let pid = std::process::id();
    (0..1000).find_map(|_| {
        let mut n = name.to_os_string();
        n.push(format!(".sweep-deleting-{pid}-{stamp}-{}", counter.fetch_add(1, Ordering::Relaxed)));
        let p = parent.join(n);
        fs::symlink_metadata(&p).is_err_and(|e| e.kind() == io::ErrorKind::NotFound).then_some(p)
    })
}

/// Why the first rename failed. Only errors that mean "something has it
/// open" are reported as in use.
fn move_aside_error(e: &io::Error) -> String {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    match e.raw_os_error() {
        _ if e.kind() == io::ErrorKind::NotFound => "No longer exists".into(),
        Some(ACCESS_DENIED | SHARING_VIOLATION | LOCK_VIOLATION) => {
            format!("In use; close the program using it and try again ({e})")
        }
        _ => format!("Couldn't move it aside to delete it ({e})"),
    }
}

/// Rename `from` to `to` in one step; never replaces anything already at
/// `to` (`std::fs::rename` replaces a file there).
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    platform::rename_no_replace(from, to)
}

/// Move `aside` back to `path` after a check failed, and skip with `why`.
/// If it can't go back, the reason says where it now is.
fn put_back(aside: &Path, path: &Path, why: &str) -> CleanOutcome {
    match rename_no_replace(aside, path) {
        Ok(()) => CleanOutcome::Skipped { reason: why.into() },
        Err(e) => CleanOutcome::Skipped {
            reason: format!("{why}; couldn't move it back ({e}), it is now at {}", aside.display()),
        },
    }
}

/// Delete a cache folder its tool would trust even half-deleted (Cargo's
/// `.cargo-ok`, Gradle's layout): move it aside in one rename, then delete the
/// moved copy. If something inside is in use, the rename fails and nothing is
/// touched. A delete that stops part-way leaves only the moved-aside copy,
/// never a half-emptied cache at the tool's path.
pub fn delete_moved_aside(path: &Path, before: u64) -> CleanOutcome {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return CleanOutcome::Skipped { reason: "Not a folder Sweep can move".into() };
    };
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let Some(aside) = aside_path(parent, name, stamp, &ASIDE) else {
        return CleanOutcome::Skipped { reason: "Couldn't find a free name to move it aside".into() };
    };
    if let Err(e) = rename_no_replace(path, &aside) {
        return CleanOutcome::Skipped { reason: move_aside_error(&e) };
    }
    // The rename moved whatever sat at `path`. A link swapped in after the
    // last check moves as a link, and a link swapped onto an ancestor means
    // the move happened somewhere else: put it back, touch nothing.
    let moved_a_link = match platform::is_reparse(&aside) {
        Ok(false) => None,
        Ok(true) => Some("Moved or replaced since the scan"),
        Err(_) => Some("Path can't be read"),
    };
    if let Some(why) = moved_a_link.or_else(|| safety::no_links_on_path(&aside).err()) {
        return put_back(&aside, path, why);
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

    #[test]
    fn an_existing_aside_name_is_never_replaced() {
        let (_t, root) = tmp();
        let pid = std::process::id();
        let taken0 = root.join(format!("cache.sweep-deleting-{pid}-77-0"));
        write(&taken0.join("someone-elses.txt"), 10);
        write(&root.join(format!("cache.sweep-deleting-{pid}-77-1")), 10); // a file
        let counter = AtomicU64::new(0);
        let got = aside_path(&root, std::ffi::OsStr::new("cache"), 77, &counter).unwrap();
        assert_eq!(got, root.join(format!("cache.sweep-deleting-{pid}-77-2")));
        assert!(taken0.join("someone-elses.txt").exists());
    }

    #[test]
    fn the_aside_name_carries_a_timestamp() {
        let (_t, root) = tmp();
        let pid = std::process::id();
        let counter = AtomicU64::new(5);
        let got = aside_path(&root, std::ffi::OsStr::new("cache"), 1_700_000_000, &counter).unwrap();
        assert_eq!(got, root.join(format!("cache.sweep-deleting-{pid}-1700000000-5")));
    }

    #[test]
    fn a_link_that_cant_be_put_back_says_where_it_is() {
        let (_t, root) = tmp();
        write(&root.join("precious").join("keep.txt"), 10);
        let aside = root.join("cache.sweep-deleting-x");
        junction(&aside, &root.join("precious"));
        // Something new already sits at the cache path: the put-back fails.
        write(&root.join("cache").join("new.txt"), 10);
        let out = put_back(&aside, &root.join("cache"), "Moved or replaced since the scan");
        assert!(
            matches!(&out, CleanOutcome::Skipped { reason } if reason.contains(&aside.display().to_string())),
            "{out:?}"
        );
        assert!(root.join("precious").join("keep.txt").exists());
    }

    #[test]
    fn a_folder_reached_through_a_linked_ancestor_is_put_back_and_skipped() {
        let (_t, root) = tmp();
        write(&root.join("real").join("cache").join("keep.txt"), 10);
        junction(&root.join("link"), &root.join("real"));
        let out = delete_moved_aside(&root.join("link").join("cache"), 10);
        assert!(matches!(&out, CleanOutcome::Skipped { reason } if reason == "Inside a link or cloud folder"), "{out:?}");
        assert!(root.join("real").join("cache").join("keep.txt").exists());
        let left: Vec<_> = fs::read_dir(root.join("real")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("cache")], "nothing left aside");
    }

    #[test]
    fn a_vanished_folder_is_reported_as_gone_and_other_errors_keep_their_message() {
        let (_t, root) = tmp();
        assert_eq!(
            delete_moved_aside(&root.join("gone"), 1),
            CleanOutcome::Skipped { reason: "No longer exists".into() }
        );
        // The aside name would exceed the 255-character name limit.
        let long = root.join("a".repeat(250));
        write(&long.join("x.bin"), 10);
        // `aside_path` can't read any candidate name (OS error 123), so every
        // name counts as taken: the folder is never moved.
        let out = delete_moved_aside(&long, 10);
        assert_eq!(out, CleanOutcome::Skipped { reason: "Couldn't find a free name to move it aside".into() });
        assert!(long.join("x.bin").exists());
    }

    #[test]
    fn move_aside_errors_are_named_exactly() {
        let e = |code: i32| io::Error::from_raw_os_error(code);
        assert_eq!(move_aside_error(&e(2)), "No longer exists");
        assert_eq!(move_aside_error(&e(3)), "No longer exists");
        for code in [5, 32, 33] {
            assert_eq!(
                move_aside_error(&e(code)),
                format!("In use; close the program using it and try again ({})", e(code))
            );
        }
        assert_eq!(move_aside_error(&e(123)), format!("Couldn't move it aside to delete it ({})", e(123)));
    }

    #[test]
    fn a_rename_never_replaces_a_file_at_the_target() {
        let (_t, root) = tmp();
        let (from, to) = (root.join("cache"), root.join("cache.sweep-deleting-x"));
        fs::write(&from, "mine").unwrap();
        fs::write(&to, "someone else's").unwrap();
        assert!(rename_no_replace(&from, &to).is_err());
        assert_eq!(fs::read_to_string(&to).unwrap(), "someone else's");
        assert_eq!(fs::read_to_string(&from).unwrap(), "mine");
        // A folder onto a file, and a free name, behave as before.
        fs::create_dir(root.join("dir")).unwrap();
        assert!(rename_no_replace(&root.join("dir"), &to).is_err());
        rename_no_replace(&root.join("dir"), &root.join("dir2")).unwrap();
        assert!(root.join("dir2").is_dir());
    }

    #[test]
    fn put_back_never_replaces_a_file_now_at_the_path() {
        let (_t, root) = tmp();
        let aside = root.join("cache.sweep-deleting-x");
        fs::write(&aside, "moved").unwrap();
        fs::write(root.join("cache"), "new").unwrap();
        let out = put_back(&aside, &root.join("cache"), "Moved or replaced since the scan");
        assert!(
            matches!(&out, CleanOutcome::Skipped { reason } if reason.contains("couldn't move it back")),
            "{out:?}"
        );
        assert_eq!(fs::read_to_string(root.join("cache")).unwrap(), "new");
        assert_eq!(fs::read_to_string(&aside).unwrap(), "moved");
    }
}
