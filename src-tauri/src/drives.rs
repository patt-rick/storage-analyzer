//! Drive enumeration and per-volume free/total space via `sysinfo`.

use std::path::Path;

use serde::Serialize;

#[derive(Clone, Serialize)]
pub struct DriveInfo {
    pub name: String, // mount point, e.g. "C:\\"
    pub total: u64,
    pub free: u64,
}

/// (total, free) bytes for the volume containing `path`. Zeros if unknown.
pub fn space_for_path(path: &Path) -> (u64, u64) {
    use sysinfo::Disks;
    let disks = Disks::new_with_refreshed_list();
    let mut best: Option<(usize, u64, u64)> = None; // (mount_len, total, free)
    let p = path.to_string_lossy().to_ascii_lowercase();
    for d in &disks {
        let mount = d.mount_point().to_string_lossy().to_ascii_lowercase();
        if p.starts_with(&mount) {
            let len = mount.len();
            if best.map_or(true, |(bl, _, _)| len > bl) {
                best = Some((len, d.total_space(), d.available_space()));
            }
        }
    }
    best.map(|(_, t, f)| (t, f)).unwrap_or((0, 0))
}

/// All mounted drives, sorted by mount point, de-duplicated.
pub fn list() -> Vec<DriveInfo> {
    use sysinfo::Disks;
    let disks = Disks::new_with_refreshed_list();
    let mut out: Vec<DriveInfo> = disks
        .iter()
        .map(|d| DriveInfo {
            name: d.mount_point().to_string_lossy().into_owned(),
            total: d.total_space(),
            free: d.available_space(),
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}
