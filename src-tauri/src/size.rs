//! What deleting a folder would free: allocated bytes, hard-linked files counted
//! once per scan, links and cloud placeholders skipped.

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::platform::{self, ATTR_DIRECTORY, ATTR_NOT_LOCAL, ATTR_REPARSE_POINT};

/// (volume serial, file id) pairs already counted in this scan.
#[derive(Default)]
pub struct Seen {
    ids: Mutex<HashSet<(u32, i64)>>,
}

pub struct Measured {
    pub bytes: u64,
    /// Folder has a `.pnpm` child: files are hard links into the pnpm store.
    pub pnpm: bool,
    /// A `.git` folder or file exists somewhere inside: a repository whose
    /// work the parent repo can't see. Such a folder is never deleted.
    pub has_git: bool,
    /// Subfolders that couldn't be listed. Anything could be in them (even a
    /// `.git`), so a folder with any is never deleted.
    pub unreadable: u64,
    /// Links (junctions, symlinks, mount points) met inside: counted, never
    /// followed. A tool cleaning the folder might follow them.
    #[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
    pub links: u64,
}

/// The identity used to de-duplicate hard links, or `None` when the file id
/// can't be trusted. Id 0 (FAT, some network shares) and -1 (u64::MAX; ReFS /
/// Dev Drive placeholder) are not unique, so those files are counted every time.
fn dedupe_key(vol: u32, id: i64) -> Option<(u32, i64)> {
    if id == 0 || id == -1 {
        None
    } else {
        Some((vol, id))
    }
}

pub fn size_of(dir: &Path, seen: &Seen, cancel: &AtomicBool) -> io::Result<Measured> {
    let pnpm = dir.join(".pnpm").is_dir();
    let mut has_git = false;
    let mut unreadable = 0u64;
    let mut links = 0u64;
    let mut bytes = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let (vol, entries) = match platform::list_dir(&d) {
            Ok(x) => x,
            Err(e) if d == dir => return Err(e),
            Err(_) => {
                // Unreadable subfolder: not sized, but counted so callers can refuse it.
                unreadable += 1;
                continue;
            }
        };
        let mut fresh: Vec<(i64, u64)> = Vec::new();
        for e in entries {
            if e.name.eq_ignore_ascii_case(".git") {
                has_git = true;
            }
            if e.attributes & ATTR_REPARSE_POINT != 0 {
                links += 1;
                continue;
            }
            if e.attributes & ATTR_DIRECTORY != 0 {
                stack.push(d.join(&e.name));
                continue;
            }
            if e.attributes & ATTR_NOT_LOCAL != 0 {
                continue;
            }
            fresh.push((e.file_id, e.allocation_size));
        }
        let mut ids = seen.ids.lock().unwrap();
        for (id, sz) in fresh {
            let counted = match dedupe_key(vol, id) {
                Some(k) => ids.insert(k),
                None => true,
            };
            if counted {
                bytes += sz;
            }
        }
    }
    Ok(Measured { bytes, pnpm, has_git, unreadable, links })
}

/// What deleting `path` on its own would free: its own hard-link set, no
/// cancel. `None` if it can't be measured.
#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
pub fn measure_alone(path: &Path) -> Option<Measured> {
    size_of(path, &Seen::default(), &AtomicBool::new(false)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{junction, tmp, write, Deny};
    use std::fs;

    fn size(p: &Path) -> Measured {
        size_of(p, &Seen::default(), &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn unreliable_file_ids_are_never_deduplicated() {
        assert_eq!(dedupe_key(1, 0), None);
        assert_eq!(dedupe_key(1, -1), None);
        assert_eq!(dedupe_key(1, 42), Some((1, 42)));
    }

    #[test]
    fn git_repo_at_any_depth_is_flagged() {
        let (_g, t) = tmp();
        write(&t.join("a.js"), 10);
        assert!(!size(&t).has_git);
        fs::create_dir_all(t.join("deep/clone/.git")).unwrap();
        assert!(size(&t).has_git);
        let (_g2, t2) = tmp();
        write(&t2.join("wt/.git"), 10); // worktree-style .git file
        assert!(size(&t2).has_git);
    }

    #[test]
    fn unreadable_subfolder_is_counted() {
        let (_g, t) = tmp();
        write(&t.join("c/a.bin"), 10);
        fs::create_dir_all(t.join("c/sub/.git")).unwrap();
        assert_eq!(size(&t.join("c")).unreadable, 0);
        let _deny = Deny::new(&t.join("c/sub"), "RD");
        let m = size(&t.join("c"));
        assert_eq!(m.unreadable, 1);
        assert!(!m.has_git, "setup: the hidden .git must be invisible");
    }

    #[test]
    fn sums_allocated_size_recursively() {
        let (_g, t) = tmp();
        write(&t.join("a.bin"), 100_000);
        write(&t.join("sub/b.bin"), 50_000);
        let s = size(&t);
        assert!(s.bytes >= 150_000);
    }

    #[test]
    fn hard_links_count_once() {
        let (_g, t) = tmp();
        write(&t.join("a.bin"), 100_000);
        let before = size(&t).bytes;
        fs::hard_link(t.join("a.bin"), t.join("b.bin")).unwrap();
        assert_eq!(size(&t).bytes, before);
    }

    #[test]
    fn hard_links_count_once_across_candidates() {
        let (_g, t) = tmp();
        write(&t.join("x/a.bin"), 100_000);
        fs::create_dir(t.join("y")).unwrap();
        fs::hard_link(t.join("x/a.bin"), t.join("y/a.bin")).unwrap();
        let seen = Seen::default();
        let no = AtomicBool::new(false);
        let x = size_of(&t.join("x"), &seen, &no).unwrap().bytes;
        let y = size_of(&t.join("y"), &seen, &no).unwrap().bytes;
        assert!(x >= 100_000);
        assert_eq!(y, 0);
    }

    #[test]
    fn does_not_follow_junctions() {
        let (_g, t) = tmp();
        write(&t.join("outside/big.bin"), 500_000);
        let c = t.join("cand");
        fs::create_dir(&c).unwrap();
        junction(&c.join("link"), &t.join("outside"));
        assert_eq!(size(&c).bytes, 0);
    }

    #[test]
    fn pnpm_layout_is_flagged() {
        let (_g, t) = tmp();
        fs::create_dir_all(t.join(".pnpm")).unwrap();
        assert!(size(&t).pnpm);
    }

    #[test]
    fn missing_folder_is_an_error_and_cancel_is_an_error() {
        let (_g, t) = tmp();
        assert!(size_of(&t.join("nope"), &Seen::default(), &AtomicBool::new(false)).is_err());
        write(&t.join("a"), 10);
        assert!(size_of(&t, &Seen::default(), &AtomicBool::new(true)).is_err());
    }

    #[test]
    fn links_inside_are_counted_never_followed() {
        let (_g, t) = tmp();
        write(&t.join("outside").join("big.bin"), 500_000);
        let c = t.join("cand");
        write(&c.join("a.bin"), 10);
        assert_eq!(size(&c).links, 0);
        fs::create_dir_all(c.join("sub")).unwrap();
        junction(&c.join("sub").join("link"), &t.join("outside"));
        let m = size(&c);
        assert_eq!(m.links, 1);
        assert!(m.bytes < 500_000, "the link's target is not counted");
    }

    #[test]
    fn measure_alone_uses_a_fresh_link_set() {
        let (_g, t) = tmp();
        write(&t.join("x/a.bin"), 100_000);
        fs::create_dir(t.join("y")).unwrap();
        fs::hard_link(t.join("x/a.bin"), t.join("y/a.bin")).unwrap();
        assert!(measure_alone(&t.join("x")).unwrap().bytes >= 100_000);
        assert!(measure_alone(&t.join("y")).unwrap().bytes >= 100_000, "alone, the link counts");
        assert!(measure_alone(&t.join("nope")).is_none());
    }
}
