//! Folder delete: permanent, or to the Recycle Bin (Recycle Bin mode, step
//! 6). `std::fs::remove_dir_all` on Windows removes links as links (never
//! follows a junction or symlink) and resists path swaps. The Recycle Bin path
//! never deletes anything permanently: an item the bin can't take is aborted
//! and reported failed.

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

/// How a source's own delete acts: permanently (the default) or into the
/// Recycle Bin (Settings: "Move to the Recycle Bin…").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Permanent,
    Recycle,
}

/// A project folder's delete (`delete_counted`), or its recycle.
pub fn counted(path: &Path, before: u64, mode: Mode) -> CleanOutcome {
    match mode {
        Mode::Permanent => delete_counted(path, before),
        Mode::Recycle => recycle(path, before),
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
#[cfg(test)]
pub fn delete_moved_aside(path: &Path, before: u64) -> CleanOutcome {
    moved_aside(path, before, Mode::Permanent)
}

/// `delete_moved_aside`, or in Recycle Bin mode: move aside the same way,
/// then recycle the moved copy, so the tool's path is never left half-done
/// either way. Restoring it from the bin puts back the moved-aside name.
pub fn moved_aside(path: &Path, before: u64, mode: Mode) -> CleanOutcome {
    let aside = match move_aside(path) {
        Ok(a) => a,
        Err(skipped) => return skipped,
    };
    let done = match mode {
        Mode::Permanent => delete_counted(&aside, before),
        Mode::Recycle => match recycle(&aside, before) {
            // The bin refused it and nothing moved: back to its place, so the
            // tool keeps its cache (an emulator keeps its folder).
            CleanOutcome::Failed { reason } if untouched(&aside, before) => {
                return match rename_no_replace(&aside, path) {
                    Ok(()) => CleanOutcome::Failed { reason },
                    Err(e) => CleanOutcome::Failed {
                        reason: format!("{reason}; couldn't move it back ({e}), it is now at {}", aside.display()),
                    },
                };
            }
            other => other,
        },
    };
    match done {
        CleanOutcome::Partial { freed, reason } => CleanOutcome::Partial {
            freed,
            reason: format!("{reason}; the rest is in {}", aside.display()),
        },
        CleanOutcome::PartlyRecycled { bytes, reason } => CleanOutcome::PartlyRecycled {
            bytes,
            reason: format!("{reason}; the rest is in {}", aside.display()),
        },
        CleanOutcome::Failed { reason } => CleanOutcome::Failed {
            reason: format!("{reason}; the folder is now {}", aside.display()),
        },
        done => done,
    }
}

/// Is the moved-aside copy all still there (nothing went anywhere)?
fn untouched(aside: &Path, before: u64) -> bool {
    size::measure_alone(aside).is_some_and(|m| m.bytes >= before)
}

/// Move `path` aside in one rename and check what moved; `Err` is the
/// outcome to report (nothing deleted, put back if it moved a link).
fn move_aside(path: &Path) -> Result<PathBuf, CleanOutcome> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(CleanOutcome::Skipped { reason: "Not a folder Sweep can move".into() });
    };
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let Some(aside) = aside_path(parent, name, stamp, &ASIDE) else {
        return Err(CleanOutcome::Skipped { reason: "Couldn't find a free name to move it aside".into() });
    };
    if let Err(e) = rename_no_replace(path, &aside) {
        return Err(CleanOutcome::Skipped { reason: move_aside_error(&e) });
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
        return Err(put_back(&aside, path, why));
    }
    Ok(aside)
}

// ------------------------------------------------------------ Recycle Bin

pub const TOO_BIG: &str = "Too big for the Recycle Bin, or this drive has none; nothing was deleted";

/// What the shell's file operation told the progress sink.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellReport {
    /// The sink refused a delete that wouldn't have gone to the bin.
    pub aborted: bool,
    /// Every delete the shell reported (at least one) succeeded and landed
    /// in the bin (`PostDeleteItem` gave the item's new place there).
    pub confirmed: bool,
    /// The operation's own error, if any.
    pub error: Option<String>,
}

/// May the shell delete this item? Only when it will go to the bin.
pub fn allow_delete(dwflags: u32) -> bool {
    use windows::Win32::UI::Shell::TSF_DELETE_RECYCLE_IF_POSSIBLE;
    dwflags & (TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32) != 0
}

/// The outcome of a recycle, from what the sink saw and what is left at the
/// path (`None`: gone; `Some(bytes)`: still there). Never "Recycled" without
/// the shell's own confirmation that the item is in the bin.
pub fn recycle_outcome(r: &ShellReport, left: Option<u64>, before: u64) -> CleanOutcome {
    let why = || {
        if r.aborted {
            TOO_BIG.to_string()
        } else {
            r.error.clone().unwrap_or_else(|| "Still there after moving it to the Recycle Bin".into())
        }
    };
    match left {
        None if r.confirmed => CleanOutcome::Recycled { bytes: before },
        None => CleanOutcome::Failed { reason: "Removed, but Windows didn't confirm it is in the Recycle Bin".into() },
        Some(left) if left < before && r.confirmed => CleanOutcome::PartlyRecycled {
            bytes: before - left,
            reason: format!("{}; only part of it went to the Recycle Bin", why()),
        },
        Some(left) if left < before => CleanOutcome::Failed {
            reason: format!("{}; part of it was removed and Windows didn't confirm it is in the Recycle Bin", why()),
        },
        Some(_) => CleanOutcome::Failed { reason: why() },
    }
}

/// Move `path` (just measured at `before` bytes, every check run right
/// before) to the Recycle Bin. Never deletes it permanently.
pub fn recycle(path: &Path, before: u64) -> CleanOutcome {
    let report = shell_recycle(path);
    let left = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Ok(m) if m.is_file() => Some(before),
        _ => Some(size::measure_alone(path).map_or(before, |m| m.bytes)),
    };
    recycle_outcome(&report, left, before)
}

#[cfg(not(test))]
fn shell_recycle(path: &Path) -> ShellReport {
    shell::recycle(path)
}

/// Tests never touch the real Recycle Bin: an item goes to a `fake-recycle-bin`
/// folder that an ancestor holds (a test without one panics). An item
/// holding a file named `TOO_BIG_FOR_BIN` is refused like one the bin can't take.
#[cfg(test)]
fn shell_recycle(path: &Path) -> ShellReport {
    static N: AtomicU64 = AtomicU64::new(0);
    if path.join("TOO_BIG_FOR_BIN").exists() {
        return ShellReport { aborted: true, confirmed: false, error: None };
    }
    let bin = path
        .ancestors()
        .skip(1)
        .map(|a| a.join("fake-recycle-bin"))
        .find(|b| b.is_dir())
        .unwrap_or_else(|| panic!("a test recycled {} without a fake-recycle-bin above it", path.display()));
    let to = bin.join(format!("{}", N.fetch_add(1, Ordering::Relaxed)));
    match fs::rename(path, &to) {
        Ok(()) => ShellReport { aborted: false, confirmed: true, error: None },
        Err(e) => ShellReport { aborted: false, confirmed: false, error: Some(e.to_string()) },
    }
}

/// The real Recycle Bin: `IFileOperation` on an STA thread of its own.
pub mod shell {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use windows::core::{implement, Ref, HRESULT, PCWSTR};
    use windows::Win32::Foundation::E_ABORT;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::{
        FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
        SHCreateItemFromParsingName, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NO_UI,
    };

    use super::{allow_delete, ShellReport};

    /// Watches the operation: refuses any delete that wouldn't go to the bin,
    /// and records whether each delete landed there.
    #[implement(IFileOperationProgressSink)]
    pub struct Sink {
        pub aborted: AtomicBool,
        pub posts: AtomicU32,
        pub all_in_bin: AtomicBool,
    }

    impl Default for Sink {
        fn default() -> Self {
            Sink { aborted: AtomicBool::new(false), posts: AtomicU32::new(0), all_in_bin: AtomicBool::new(true) }
        }
    }

    type R = windows::core::Result<()>;

    impl IFileOperationProgressSink_Impl for Sink_Impl {
        fn StartOperations(&self) -> R {
            Ok(())
        }
        fn FinishOperations(&self, _: HRESULT) -> R {
            Ok(())
        }
        fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> R {
            Ok(())
        }
        fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> R {
            Ok(())
        }
        fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> R {
            Ok(())
        }
        fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> R {
            Ok(())
        }
        fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> R {
            Ok(())
        }
        fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> R {
            Ok(())
        }
        fn PreDeleteItem(&self, dwflags: u32, _: Ref<IShellItem>) -> R {
            if allow_delete(dwflags) {
                Ok(())
            } else {
                // Would be deleted permanently: never.
                self.aborted.store(true, Ordering::SeqCst);
                Err(E_ABORT.into())
            }
        }
        fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, hrdelete: HRESULT, newly: Ref<IShellItem>) -> R {
            self.posts.fetch_add(1, Ordering::SeqCst);
            if hrdelete.is_err() || newly.is_null() {
                self.all_in_bin.store(false, Ordering::SeqCst);
            }
            Ok(())
        }
        fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> R {
            Ok(())
        }
        fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> R {
            Ok(())
        }
        fn UpdateProgress(&self, _: u32, _: u32) -> R {
            Ok(())
        }
        fn ResetTimer(&self) -> R {
            Ok(())
        }
        fn PauseTimer(&self) -> R {
            Ok(())
        }
        fn ResumeTimer(&self) -> R {
            Ok(())
        }
    }

    /// Recycle `path` on a new STA thread.
    pub fn recycle(path: &Path) -> ShellReport {
        let p: PathBuf = path.to_path_buf();
        std::thread::Builder::new()
            .name("sweep-recycle".into())
            .spawn(move || run(&p))
            .map_err(|e| e.to_string())
            .and_then(|h| h.join().map_err(|_| "The Recycle Bin call crashed".to_string()))
            .unwrap_or_else(|e| ShellReport { aborted: false, confirmed: false, error: Some(e) })
    }

    fn run(path: &Path) -> ShellReport {
        let failed = |e: String| ShellReport { aborted: false, confirmed: false, error: Some(e) };
        if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_err() {
            return failed("Couldn't start the Recycle Bin call".into());
        }
        // Every COM object is released inside `operate`, before CoUninitialize.
        let report = operate(path).unwrap_or_else(|e| failed(e.message()));
        unsafe { CoUninitialize() };
        report
    }

    fn operate(path: &Path) -> windows::core::Result<ShellReport> {
        use std::os::windows::ffi::OsStrExt;
        // Lossless: a name NTFS allows but Unicode doesn't stays itself.
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let sink = windows::core::ComObject::new(Sink::default());
        let callback: IFileOperationProgressSink = sink.to_interface();
        unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            // Recycle, no UI of any kind (no prompt can turn into a
            // permanent delete), fail on the first error.
            op.SetOperationFlags(FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_NO_UI | FOFX_EARLYFAILURE)?;
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)?;
            let cookie = op.Advise(&callback)?;
            op.DeleteItem(&item, None)?;
            let performed = op.PerformOperations();
            let any_aborted = op.GetAnyOperationsAborted().map_or(true, |b| b.as_bool());
            let _ = op.Unadvise(cookie);
            let aborted = sink.aborted.load(Ordering::SeqCst);
            let confirmed = !aborted
                && !any_aborted
                && sink.posts.load(Ordering::SeqCst) > 0
                && sink.all_in_bin.load(Ordering::SeqCst);
            let error = performed.err().map(|e| e.message()).filter(|m| !m.is_empty());
            Ok(ShellReport { aborted, confirmed, error })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_sink_refuses_a_delete_that_would_not_go_to_the_bin() {
            let sink = windows::core::ComObject::new(Sink::default());
            let i: IFileOperationProgressSink = sink.to_interface();
            let refused = unsafe { i.PreDeleteItem(0, None::<&IShellItem>) };
            assert_eq!(refused.unwrap_err().code(), E_ABORT);
            assert!(sink.aborted.load(Ordering::SeqCst));

            let sink = windows::core::ComObject::new(Sink::default());
            let i: IFileOperationProgressSink = sink.to_interface();
            assert!(unsafe { i.PreDeleteItem(128, None::<&IShellItem>) }.is_ok(), "TSF_DELETE_RECYCLE_IF_POSSIBLE");
            assert!(!sink.aborted.load(Ordering::SeqCst));
        }

        #[test]
        fn a_delete_not_landing_in_the_bin_is_not_confirmed() {
            let sink = windows::core::ComObject::new(Sink::default());
            let i: IFileOperationProgressSink = sink.to_interface();
            unsafe { i.PostDeleteItem(0, None::<&IShellItem>, HRESULT(0), None::<&IShellItem>) }.unwrap();
            assert_eq!(sink.posts.load(Ordering::SeqCst), 1);
            assert!(!sink.all_in_bin.load(Ordering::SeqCst), "no new item in the bin");
        }

        /// The real Recycle Bin (run by hand: it leaves entries in the bin).
        /// A folder holding a junction goes to the bin whole; the junction's
        /// target is untouched.
        #[test]
        #[ignore = "uses the real Recycle Bin"]
        fn recycle_end_to_end() {
            let (_t, root) = crate::testutil::tmp();
            let target = root.join("target-outside");
            crate::testutil::write(&target.join("keep.bin"), 10);
            let item = root.join("sweep-recycle-test");
            crate::testutil::write(&item.join("a.bin"), 1000);
            crate::testutil::junction(&item.join("link"), &target);
            let r = recycle(&item);
            assert_eq!(r, ShellReport { aborted: false, confirmed: true, error: None });
            assert!(!item.exists());
            assert!(target.join("keep.bin").exists(), "a junction's target is never touched");
        }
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

    #[test]
    fn a_recycle_is_reported_only_when_windows_confirms_it() {
        let ok = ShellReport { aborted: false, confirmed: true, error: None };
        let unconfirmed = ShellReport { aborted: false, confirmed: false, error: None };
        let aborted = ShellReport { aborted: true, confirmed: false, error: Some("cancelled".into()) };
        let failed = ShellReport { aborted: false, confirmed: false, error: Some("In use".into()) };
        assert_eq!(recycle_outcome(&ok, None, 10), CleanOutcome::Recycled { bytes: 10 });
        // Gone, but nothing confirmed it landed in the bin: never "Recycled".
        assert!(matches!(recycle_outcome(&unconfirmed, None, 10), CleanOutcome::Failed { reason } if reason.contains("didn't confirm")));
        // The bin can't take it (spec: too-large item aborted and reported failed).
        assert_eq!(recycle_outcome(&aborted, Some(10), 10), CleanOutcome::Failed { reason: TOO_BIG.into() });
        assert_eq!(recycle_outcome(&failed, Some(10), 10), CleanOutcome::Failed { reason: "In use".into() });
        assert!(matches!(recycle_outcome(&ok, Some(4), 10), CleanOutcome::PartlyRecycled { bytes: 6, .. }));
        assert!(matches!(recycle_outcome(&failed, Some(4), 10), CleanOutcome::Failed { reason } if reason.contains("didn't confirm")));
        assert!(matches!(recycle_outcome(&ok, Some(10), 10), CleanOutcome::Failed { .. }), "still there");
    }

    #[test]
    fn only_a_delete_into_the_bin_is_allowed() {
        assert!(!allow_delete(0));
        assert!(allow_delete(128));
        assert!(allow_delete(128 | 4));
        assert!(!allow_delete(4));
    }

    #[test]
    fn recycle_mode_moves_to_the_bin_and_too_big_deletes_nothing() {
        let (_t, root) = tmp();
        fs::create_dir_all(root.join("fake-recycle-bin")).unwrap();
        write(&root.join("p/node_modules/a.bin"), 100);
        assert_eq!(counted(&root.join("p/node_modules"), 100, Mode::Recycle), CleanOutcome::Recycled { bytes: 100 });
        assert!(!root.join("p/node_modules").exists());
        assert_eq!(fs::read_dir(root.join("fake-recycle-bin")).unwrap().count(), 1, "in the bin");

        write(&root.join("q/big/TOO_BIG_FOR_BIN"), 100);
        assert_eq!(counted(&root.join("q/big"), 100, Mode::Recycle), CleanOutcome::Failed { reason: TOO_BIG.into() });
        assert!(root.join("q/big/TOO_BIG_FOR_BIN").exists(), "never deleted permanently instead");
    }

    #[test]
    fn recycle_mode_moves_aside_first_and_says_where_a_refused_copy_is() {
        let (_t, root) = tmp();
        fs::create_dir_all(root.join("fake-recycle-bin")).unwrap();
        write(&root.join("cache/x.bin"), 100);
        assert_eq!(moved_aside(&root.join("cache"), 100, Mode::Recycle), CleanOutcome::Recycled { bytes: 100 });
        assert!(!root.join("cache").exists());
        write(&root.join("big/TOO_BIG_FOR_BIN"), 100);
        assert_eq!(moved_aside(&root.join("big"), 100, Mode::Recycle), CleanOutcome::Failed { reason: TOO_BIG.into() });
        assert!(root.join("big/TOO_BIG_FOR_BIN").exists(), "refused by the bin: back in its place, whole");
        let names: Vec<_> = fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(!names.iter().any(|n| n.contains("sweep-deleting")), "{names:?}");
    }
}
