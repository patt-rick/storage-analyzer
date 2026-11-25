//! Windows filesystem primitives: attributes, verbatim paths, bulk listing.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_FILES, ERROR_SUCCESS, HANDLE, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FileIdBothDirectoryInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

pub const ATTR_DIRECTORY: u32 = 0x10;
pub const ATTR_REPARSE_POINT: u32 = 0x400;
pub const ATTR_OFFLINE: u32 = 0x1000;
pub const ATTR_RECALL_ON_OPEN: u32 = 0x0004_0000;
pub const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
/// Cloud placeholder / offline: reading would download, and size isn't local.
pub const ATTR_NOT_LOCAL: u32 = ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS;
/// Reparse tags of a junction (mount point) and of a symbolic link.
pub const TAG_MOUNT_POINT: u32 = 0xA000_0003;
pub const TAG_SYMLINK: u32 = 0xA000_000C;
/// `CREATE_NO_WINDOW` process creation flag.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// `BELOW_NORMAL_PRIORITY_CLASS` process creation flag.
pub const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;

/// Put the calling thread in background mode (low CPU, I/O and memory
/// priority) for the rest of its life. `false` if Windows refused (e.g. it
/// already is).
pub fn enter_background_mode() -> bool {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }.is_ok()
}

/// Is `path` itself a reparse point (junction, symlink, mount point, cloud
/// placeholder)? Never follows the link.
pub fn is_reparse(path: &Path) -> io::Result<bool> {
    Ok(fs::symlink_metadata(path)?.file_attributes() & ATTR_REPARSE_POINT != 0)
}

/// NUL-terminated `\\?\` form of an absolute path (long-path safe).
/// Callers must pass absolute, normalized paths (no `.`/`..` components).
pub fn verbatim(path: &Path) -> Vec<u16> {
    debug_assert!(path.is_absolute(), "verbatim needs an absolute path: {path:?}");
    let bs = b'\\' as u16;
    let raw: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .map(|c| if c == b'/' as u16 { bs } else { c })
        .collect();
    let mut out: Vec<u16> = Vec::with_capacity(raw.len() + 8);
    if raw.starts_with(&[bs, bs, b'?' as u16, bs]) {
        out.extend_from_slice(&raw);
    } else if raw.starts_with(&[bs, bs]) {
        out.extend(r"\\?\UNC".encode_utf16());
        out.extend_from_slice(&raw[1..]);
    } else {
        out.extend(r"\\?\".encode_utf16());
        out.extend_from_slice(&raw);
    }
    out.push(0);
    out
}

/// One entry of a directory listing.
pub struct RawEntry {
    pub name: OsString,
    pub attributes: u32,
    /// Bytes allocated on disk (what deleting frees).
    pub allocation_size: u64,
    /// NTFS file id; equal for hard links of one file. 0 when unknown.
    pub file_id: i64,
    /// The reparse tag when `attributes` has `ATTR_REPARSE_POINT` (the
    /// listing reports it in place of the EA size), else 0.
    pub reparse_tag: u32,
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// List a directory in bulk without following reparse points. Returns the
/// volume serial number and the entries (no `.`/`..`).
pub fn list_dir(path: &Path) -> io::Result<(u32, Vec<RawEntry>)> {
    let wide = verbatim(path);
    let h = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map_err(io::Error::from)?;
    let h = Handle(h);

    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(h.0, &mut info) }.map_err(io::Error::from)?;

    // 64 KiB, 8-byte aligned: each FILE_ID_BOTH_DIR_INFO starts 8-aligned.
    let mut buf = vec![0u64; 8192];
    let mut out = Vec::new();
    let mut first = true;
    loop {
        let r = unsafe {
            GetFileInformationByHandleEx(
                h.0,
                FileIdBothDirectoryInfo,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
            )
        };
        if let Err(e) = r {
            // An empty volume root has no `.`/`..`, so the first call may report
            // FILE_NOT_FOUND instead of NO_MORE_FILES.
            if e.code() == ERROR_NO_MORE_FILES.to_hresult()
                || (first && e.code() == ERROR_FILE_NOT_FOUND.to_hresult())
            {
                break;
            }
            return Err(e.into());
        }
        first = false;
        let base = buf.as_ptr() as *const u8;
        let mut off = 0usize;
        loop {
            // SAFETY: the API wrote a chain of entries into `buf`; `off` follows
            // NextEntryOffset, which stays inside the buffer.
            // `p` stays a raw pointer: FileName is a 1-element array, so the name
            // is read through a pointer derived from `p`, not from a reference.
            let p = unsafe { base.add(off) } as *const FILE_ID_BOTH_DIR_INFO;
            let e = unsafe { &*p };
            let len = (e.FileNameLength / 2) as usize;
            let name16 = unsafe {
                std::slice::from_raw_parts(
                    std::ptr::addr_of!((*p).FileName) as *const u16,
                    len,
                )
            };
            let dot = b'.' as u16;
            if name16 != [dot] && name16 != [dot, dot] {
                out.push(RawEntry {
                    name: OsString::from_wide(name16),
                    attributes: e.FileAttributes,
                    allocation_size: e.AllocationSize.max(0) as u64,
                    file_id: e.FileId,
                    reparse_tag: if e.FileAttributes & ATTR_REPARSE_POINT != 0 { e.EaSize } else { 0 },
                });
            }
            if e.NextEntryOffset == 0 {
                break;
            }
            off += e.NextEntryOffset as usize;
        }
    }
    Ok((info.dwVolumeSerialNumber, out))
}

/// Rename `from` to `to` in one step (`MoveFileExW` without
/// `MOVEFILE_REPLACE_EXISTING` or `MOVEFILE_COPY_ALLOWED`): fails if anything
/// exists at `to`, and never copies across volumes.
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
    let wide = |p: &Path| -> Vec<u16> {
        if p.is_absolute() {
            verbatim(p)
        } else {
            p.as_os_str().encode_wide().chain(Some(0)).collect()
        }
    };
    let (f, t) = (wide(from), wide(to));
    unsafe { MoveFileExW(PCWSTR(f.as_ptr()), PCWSTR(t.as_ptr()), MOVE_FILE_FLAGS(0)) }.map_err(|e| {
        // A Win32 error comes back as HRESULT 0x8007xxxx: keep its code so
        // `io::Error::kind` still names it (NotFound, ...).
        let h = e.code().0 as u32;
        if h & 0xFFFF_0000 == 0x8007_0000 {
            io::Error::from_raw_os_error((h & 0xFFFF) as i32)
        } else {
            io::Error::other(e)
        }
    })
}

/// The system Windows folder (`C:\Windows`), from the OS rather than the
/// user-settable `SystemRoot` variable. `GetSystemWindowsDirectoryW`, not
/// `GetWindowsDirectoryW`: on a terminal server the latter can be a
/// per-user folder. `None` on failure.
pub fn windows_dir() -> Option<std::path::PathBuf> {
    use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
    (n > 0 && n < buf.len()).then(|| std::path::PathBuf::from(OsString::from_wide(&buf[..n])))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn win32(e: WIN32_ERROR) -> io::Result<()> {
    if e == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(e.0 as i32))
    }
}

/// A `REG_SZ` (or unexpanded `REG_EXPAND_SZ`) value under `HKEY_CURRENT_USER\<key>`; `None` if the key or
/// the value doesn't exist.
pub fn user_reg_get(key: &str, name: &str) -> io::Result<Option<String>> {
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
    };
    let (k, n) = (wide(key), wide(name));
    let get = |buf: Option<&mut [u16]>, len: &mut u32| unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(k.as_ptr()),
            PCWSTR(n.as_ptr()),
            // A value someone rewrote as REG_EXPAND_SZ is read as written,
            // not refused (it would then fail every start and every Save).
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
            None,
            buf.map(|b| b.as_mut_ptr().cast()),
            Some(std::ptr::from_mut(len)),
        )
    };
    // The value may grow between asking its size and reading it: retry.
    for _ in 0..3 {
        let mut len = 0u32;
        let r = get(None, &mut len);
        if r == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        win32(r)?;
        let mut buf = vec![0u16; (len as usize).div_ceil(2)];
        let r = get(Some(&mut buf), &mut len);
        if r == ERROR_MORE_DATA {
            continue;
        }
        if r == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        win32(r)?;
        let chars = ((len as usize) / 2).min(buf.len());
        let s = &buf[..chars];
        let s = s.strip_suffix(&[0]).unwrap_or(s);
        return Ok(Some(String::from_utf16_lossy(s)));
    }
    Err(io::Error::other("registry value kept changing"))
}

/// Set a `REG_SZ` value under `HKEY_CURRENT_USER\<key>` (the key is created
/// if missing).
pub fn user_reg_set(key: &str, name: &str, data: &str) -> io::Result<()> {
    use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
    let (k, n, d) = (wide(key), wide(name), wide(data));
    win32(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(k.as_ptr()),
            PCWSTR(n.as_ptr()),
            REG_SZ.0,
            Some(d.as_ptr().cast()),
            (d.len() * 2) as u32,
        )
    })
}

/// Remove a value under `HKEY_CURRENT_USER\<key>`; a missing one is fine.
pub fn user_reg_delete(key: &str, name: &str) -> io::Result<()> {
    use windows::Win32::System::Registry::{RegDeleteKeyValueW, HKEY_CURRENT_USER};
    let (k, n) = (wide(key), wide(name));
    let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr())) };
    if r == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    win32(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_registry_strings_round_trip() {
        let key = crate::testutil::TestKey::new();
        assert_eq!(user_reg_get(&key.0, "v").unwrap(), None, "no key yet");
        let data = r#""C:\Program Files\Sweep\Sweep.exe" --background"#;
        user_reg_set(&key.0, "v", data).unwrap();
        assert_eq!(user_reg_get(&key.0, "v").unwrap().as_deref(), Some(data));
        assert_eq!(user_reg_get(&key.0, "other").unwrap(), None, "no such value");
        user_reg_delete(&key.0, "v").unwrap();
        assert_eq!(user_reg_get(&key.0, "v").unwrap(), None);
        user_reg_delete(&key.0, "v").unwrap(); // deleting a missing value is fine
    }

    #[test]
    fn an_expandable_string_value_is_read_as_written() {
        use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_EXPAND_SZ};
        let key = crate::testutil::TestKey::new();
        let (k, n, d) = (wide(&key.0), wide("v"), wide(r"%LOCALAPPDATA%\Sweep\Sweep.exe"));
        let r = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(k.as_ptr()),
                PCWSTR(n.as_ptr()),
                REG_EXPAND_SZ.0,
                Some(d.as_ptr().cast()),
                (d.len() * 2) as u32,
            )
        };
        win32(r).unwrap();
        assert_eq!(user_reg_get(&key.0, "v").unwrap().as_deref(), Some(r"%LOCALAPPDATA%\Sweep\Sweep.exe"));
    }

    #[test]
    fn a_thread_enters_background_mode_once() {
        std::thread::spawn(|| {
            assert!(enter_background_mode(), "first call");
            // Windows refuses a second BEGIN on a thread already in background
            // mode: proof the first one took.
            assert!(!enter_background_mode(), "already in background mode");
        })
        .join()
        .unwrap();
    }
    use crate::testutil::{junction, write};

    #[test]
    fn windows_dir_is_a_plain_local_folder() {
        let d = crate::platform::windows_dir().expect("windows dir");
        assert!(d.is_dir(), "{d:?}");
        assert!(crate::sources::caches::usable_base(&d), "{d:?}");
    }

    #[test]
    fn verbatim_adds_prefix_and_backslashes() {
        let w = verbatim(Path::new("C:/a/b"));
        assert_eq!(String::from_utf16_lossy(&w[..w.len() - 1]), r"\\?\C:\a\b");
        let u = verbatim(Path::new(r"\\srv\share\x"));
        assert_eq!(String::from_utf16_lossy(&u[..u.len() - 1]), r"\\?\UNC\srv\share\x");
        let v = verbatim(Path::new(r"\\?\C:\x"));
        assert_eq!(String::from_utf16_lossy(&v[..v.len() - 1]), r"\\?\C:\x");
    }

    #[test]
    fn junction_is_reparse_dir_is_not() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("real");
        fs::create_dir(&real).unwrap();
        let link = t.path().join("link");
        junction(&link, &real);
        assert!(!is_reparse(&real).unwrap());
        assert!(is_reparse(&link).unwrap());
    }

    #[test]
    fn list_dir_reports_files_dirs_and_allocation() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("big.bin"), 100_000);
        fs::create_dir(t.path().join("sub")).unwrap();
        let (_vol, entries) = list_dir(t.path()).unwrap();
        assert_eq!(entries.len(), 2, "no . or .. entries");
        let big = entries.iter().find(|e| e.name == "big.bin").unwrap();
        assert!(big.allocation_size >= 100_000);
        assert_eq!(big.attributes & ATTR_DIRECTORY, 0);
        let sub = entries.iter().find(|e| e.name == "sub").unwrap();
        assert_ne!(sub.attributes & ATTR_DIRECTORY, 0);
    }

    #[test]
    fn hard_links_share_a_file_id() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("a"), 10_000);
        fs::hard_link(t.path().join("a"), t.path().join("b")).unwrap();
        let (_vol, entries) = list_dir(t.path()).unwrap();
        let a = entries.iter().find(|e| e.name == "a").unwrap();
        let b = entries.iter().find(|e| e.name == "b").unwrap();
        assert_eq!(a.file_id, b.file_id);
        assert_ne!(a.file_id, 0);
    }
}
