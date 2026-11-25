//! Android leftovers (spec: Android): emulators (AVDs), system images no
//! emulator uses, and every build-tools version but the newest. All are
//! folders, never pre-ticked, and deleted by Sweep itself, moved aside first.
//! Sweep never runs `avdmanager`: it deletes whatever folder an `.ini`
//! names, wherever that is (plan, review folded in).

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use super::caches::{gradle_busy, on_network, usable_base};
use super::project::{norm, try_norm, SkipSet};
use super::{ScanCtx, Source};
use crate::defaults;
use crate::delete;
use crate::git::GitBadge;
use crate::model::{Candidate, CandidateKind, CleanOutcome};
use crate::platform;
use crate::running::{ProcInfo, Processes, SystemProcesses};
use crate::safety;
use crate::size::{self, Measured};
use crate::store::Settings;

pub const GROUP: &str = "Android";
pub const AVD_PREFIX: &str = "android:avd:";
pub const IMAGE_PREFIX: &str = "android:system-image:";
pub const TOOLS_PREFIX: &str = "android:build-tools:";

// ------------------------------------------------------------- locations

/// The variables the Android tools read for their folders. Set but empty
/// counts as unset.
#[derive(Debug, Clone, Default)]
pub struct AndroidEnv {
    pub avd_home: Option<PathBuf>,
    pub user_home: Option<PathBuf>,
    pub prefs_root: Option<PathBuf>,
    pub sdk_home: Option<PathBuf>,
    pub emulator_home: Option<PathBuf>,
    pub android_home: Option<PathBuf>,
    pub sdk_root: Option<PathBuf>,
    pub user_profile: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
}

impl AndroidEnv {
    pub fn from_vars(get: impl Fn(&str) -> Option<OsString>) -> Self {
        let v = |k: &str| get(k).filter(|s| !s.is_empty()).map(PathBuf::from);
        AndroidEnv {
            avd_home: v("ANDROID_AVD_HOME"),
            user_home: v("ANDROID_USER_HOME"),
            prefs_root: v("ANDROID_PREFS_ROOT"),
            sdk_home: v("ANDROID_SDK_HOME"),
            emulator_home: v("ANDROID_EMULATOR_HOME"),
            android_home: v("ANDROID_HOME"),
            sdk_root: v("ANDROID_SDK_ROOT"),
            user_profile: v("USERPROFILE"),
            local_app_data: v("LOCALAPPDATA"),
        }
    }

    pub fn from_process() -> Self {
        AndroidEnv::from_vars(|k| std::env::var_os(k))
    }

    /// Spec: `ANDROID_AVD_HOME`, else `%ANDROID_USER_HOME%\avd`, else
    /// `%USERPROFILE%\.android\avd`. The first one set decides; if it isn't a
    /// usable local path, AVDs aren't looked for at all.
    pub fn avd_dir(&self) -> Option<PathBuf> {
        let base = match (&self.avd_home, &self.user_home) {
            (Some(p), _) => p.clone(),
            (None, Some(u)) => u.join("avd"),
            (None, None) => self.user_profile.as_ref()?.join(".android").join("avd"),
        };
        usable_base(&base).then_some(base)
    }

    /// Spec: `ANDROID_HOME`, else `ANDROID_SDK_ROOT`, else
    /// `%LOCALAPPDATA%\Android\Sdk`. Both set but different: none (the
    /// tools refuse that too).
    pub fn sdk_dir(&self) -> Option<PathBuf> {
        if let (Some(a), Some(b)) = (&self.android_home, &self.sdk_root) {
            if !a.as_os_str().eq_ignore_ascii_case(b.as_os_str()) {
                return None;
            }
        }
        let base = match (&self.android_home, &self.sdk_root) {
            (Some(p), _) | (None, Some(p)) => p.clone(),
            (None, None) => self.local_app_data.as_ref()?.join("Android").join("Sdk"),
        };
        usable_base(&base).then_some(base)
    }

    /// The tools may keep AVDs somewhere else too: then no system image can
    /// be called unused.
    fn other_avd_homes(&self) -> bool {
        self.prefs_root.is_some() || self.sdk_home.is_some() || self.emulator_home.is_some()
    }
}

// --------------------------------------------------------------- helpers

/// A plain AVD, version or image-folder name: letters, digits, `.`, `_`,
/// `-`, not starting with `-` or `.`, no `..`.
pub fn plain_name(s: &str) -> bool {
    s.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !s.contains("..")
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// A build-tools version: 1–4 dot-separated numbers (trailing zeros don't
/// count), then optionally `-rc<N>`, which sorts below the release.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    nums: Vec<u64>,
    release: bool,
    rc: u64,
}

impl Version {
    pub fn is_release(&self) -> bool {
        self.release
    }
}

pub fn parse_version(s: &str) -> Option<Version> {
    let (main, rc) = match s.split_once('-') {
        None => (s, None),
        Some((m, suffix)) => {
            let n = suffix.strip_prefix("rc")?;
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (m, Some(n.parse().ok()?))
        }
    };
    let parts: Vec<&str> = main.split('.').collect();
    if parts.is_empty() || parts.len() > 4 || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let mut nums: Vec<u64> = parts.iter().map(|p| p.parse().ok()).collect::<Option<_>>()?;
    while nums.len() > 1 && nums.last() == Some(&0) {
        nums.pop();
    }
    Some(Version { nums, release: rc.is_none(), rc: rc.unwrap_or(0) })
}

/// Of `names` (build-tools folders), the ones to offer: never a folder that
/// isn't a version, never the newest release or anything newer, never two
/// folders that are the same version.
pub fn old_build_tools(names: &[String]) -> Vec<String> {
    let mut by_version: BTreeMap<Version, Vec<&String>> = BTreeMap::new();
    for n in names {
        if let Some(v) = parse_version(n) {
            by_version.entry(v).or_default().push(n);
        }
    }
    let keep_from = by_version
        .keys()
        .filter(|v| v.is_release())
        .max()
        .or_else(|| by_version.keys().max())
        .cloned();
    let Some(keep_from) = keep_from else { return vec![] };
    by_version
        .into_iter()
        .filter(|(v, same)| *v < keep_from && same.len() == 1)
        .map(|(_, same)| same[0].clone())
        .collect()
}

/// `key=value` lines (an Android `.ini` or `config.ini`), trimmed.
pub fn ini_values(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

/// A path's canonical form, as a key: the same folder however it is written
/// (case, 8.3 names, junctions, `\\?\`). `Ok(None)`: nothing is there.
/// `Err`: can't tell.
fn canon_key(p: &Path) -> Result<Option<String>, ()> {
    match fs::canonicalize(p) {
        Ok(c) => Ok(Some(c.to_string_lossy().to_lowercase())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// The key of where `p` is, whether or not anything is there now: its
/// folder's canonical form plus its own name. `None`: can't tell.
fn place_key(p: &Path) -> Option<String> {
    let parent = fs::canonicalize(p.parent()?).ok()?;
    Some(parent.join(p.file_name()?).to_string_lossy().to_lowercase())
}

/// A sysdir value as written in `config.ini`: relative to the SDK, or
/// absolute. `None` for anything that could climb or jump (`.`, `..`, a
/// root without a drive).
fn resolve_sysdir(value: &str, sdk: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let v = value.replace('/', "\\");
    let p = Path::new(v.trim_end_matches('\\'));
    // By segment: `components()` drops a `.` in the middle of a path.
    let odd = v.split('\\').any(|seg| seg == "." || seg == "..")
        || p.components().any(|c| matches!(c, Component::CurDir | Component::ParentDir));
    if odd || p.as_os_str().is_empty() {
        return None;
    }
    if p.is_absolute() {
        return Some(p.to_path_buf());
    }
    if p.has_root() || p.components().any(|c| matches!(c, Component::Prefix(_))) {
        return None;
    }
    Some(sdk.join(p))
}

/// The system images an emulator's `config.ini` uses. `None` when that
/// can't be told for sure.
pub fn images_used(cfg: &HashMap<String, String>, sdk: &Path) -> Option<Vec<PathBuf>> {
    let mut used = Vec::new();
    for k in ["image.sysdir.1", "image.sysdir.2"] {
        if let Some(v) = cfg.get(k).filter(|v| !v.is_empty()) {
            used.push(resolve_sysdir(v, sdk)?);
        }
    }
    if used.is_empty() {
        // The emulator derives it from these; anything odd: can't tell.
        let (t, tag, abi) = (cfg.get("target")?, cfg.get("tag.id")?, cfg.get("abi.type")?);
        if ![t, tag, abi].iter().all(|s| plain_name(s)) {
            return None;
        }
        used.push(sdk.join("system-images").join(t).join(tag).join(abi));
    }
    Some(used)
}

/// Does an AVD folder hold an emulator lock (a running emulator, or one
/// that crashed)? Any top-level entry named `*.lock`.
pub fn has_lock(avd: &Path) -> std::io::Result<bool> {
    for e in fs::read_dir(avd)? {
        let name = e?.file_name().to_string_lossy().to_ascii_lowercase();
        if name.ends_with(".lock") {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_plain_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
        && platform::is_reparse(p).is_ok_and(|r| !r)
}

fn is_plain_file(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_file()) && platform::is_reparse(p).is_ok_and(|r| !r)
}

/// Subfolder names of `dir`, plain folders only; `None` if it can't be listed.
fn subdirs(dir: &Path) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).ok()? {
        let e = e.ok()?;
        let name = e.file_name().to_string_lossy().into_owned();
        if is_plain_dir(&e.path()) {
            out.push(name);
        }
    }
    Some(out)
}

fn holds_package(dir: &Path) -> bool {
    dir.join("source.properties").exists() || dir.join("package.xml").exists()
}

fn is_emulator(p: &ProcInfo) -> bool {
    p.name == "emulator.exe" || p.name.starts_with("emulator64-") || p.name.starts_with("qemu-system-")
}

// ------------------------------------------------------------------ AVDs

/// An AVD folder directly in the AVD dir, and the `.ini` files there that
/// point at it.
#[derive(Debug, Clone)]
struct AvdRow {
    folder: PathBuf,
    name: String,
    inis: Vec<PathBuf>,
}

/// What the AVD dir holds: the rows Sweep may offer, and every system image
/// any emulator uses (`None`: can't be sure, so no image is offered).
struct AvdScan {
    rows: Vec<AvdRow>,
    used: Option<Vec<String>>,
}

/// The folder an `.ini` names: `path=`, else `path.rel=` (relative to the
/// AVD dir's parent, the `.android` folder).
fn ini_target(ini: &Path, avd_dir: &Path) -> Option<PathBuf> {
    let v = ini_values(&fs::read_to_string(ini).ok()?);
    if let Some(p) = v.get("path").filter(|p| !p.is_empty()) {
        // A relative `path=` would be read against Sweep's own folder.
        let p = PathBuf::from(p.replace('/', "\\"));
        return p.is_absolute().then_some(p);
    }
    let rel = v.get("path.rel").filter(|p| !p.is_empty())?;
    Some(avd_dir.parent()?.join(rel.replace('/', "\\")))
}

fn scan_avds(avd_dir: &Path, sdk: Option<&Path>) -> AvdScan {
    let entries = match fs::read_dir(avd_dir) {
        Ok(rd) => rd,
        // No AVD dir: not found, so no image can be called unused (spec).
        Err(_) => return AvdScan { rows: vec![], used: None },
    };
    let mut sure = true;
    let mut folders: Vec<PathBuf> = Vec::new();
    let mut inis: Vec<PathBuf> = Vec::new();
    for e in entries {
        let Ok(e) = e else {
            sure = false;
            continue;
        };
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if name.ends_with(".avd") && is_plain_dir(&p) && p.join("config.ini").exists() {
            folders.push(p);
        } else if name.ends_with(".ini") {
            inis.push(p);
        }
    }
    let mut used: Vec<String> = Vec::new();
    // Every image an emulator names, by canonical path. One that isn't on
    // disk can't be any image folder; one Sweep can't resolve makes it unsure.
    let mut config_read = |folder: &Path| -> bool {
        let Some(sdk) = sdk else { return false };
        let Some(paths) = fs::read_to_string(folder.join("config.ini")).ok().and_then(|t| images_used(&ini_values(&t), sdk)) else {
            return false;
        };
        for p in paths {
            match canon_key(&p) {
                Ok(Some(k)) => used.push(k),
                Ok(None) => {}
                Err(()) => return false,
            }
        }
        true
    };
    // Every emulator, wherever its folder is, counts for the images in use.
    let mut pointed: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for ini in &inis {
        let target = ini_target(ini, avd_dir).filter(|_| is_plain_file(ini));
        match target.as_deref().map(|t| (t, canon_key(t))) {
            Some((t, Ok(Some(k)))) => {
                sure &= config_read(t);
                pointed.entry(k).or_default().push(ini.clone());
            }
            // Unreadable, or its folder is gone: unsure.
            _ => sure = false,
        }
    }
    let mut rows = Vec::new();
    for folder in folders {
        let Ok(Some(key)) = canon_key(&folder) else {
            sure = false;
            continue;
        };
        let inis = pointed.remove(&key).unwrap_or_default();
        if inis.is_empty() {
            sure &= config_read(&folder);
        }
        let name = match inis.as_slice() {
            [one] => one.file_stem(),
            _ => folder.file_stem(),
        }
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
        rows.push(AvdRow { folder, name, inis });
    }
    AvdScan { rows, used: sure.then_some(used) }
}

// ------------------------------------------------------------- the source

/// One row before it becomes a `Candidate`: what detect shows and what the
/// clean re-finds (the same rules both times).
#[derive(Debug, Clone)]
struct Found {
    id: String,
    path: PathBuf,
    label: String,
    /// `Err(reason)`: shown, refused.
    assessed: Result<(), String>,
    /// AVD rows: the `.ini` files that go with the folder.
    inis: Vec<PathBuf>,
}

/// Emulators, unused system images and old build-tools.
pub struct AndroidSource {
    env: AndroidEnv,
    /// The user's exclusions only: these folders sit in tool areas by design.
    user: SkipSet,
    procs: Box<dyn Processes>,
    /// Delete or recycle (Recycle Bin mode).
    mode: delete::Mode,
}

impl AndroidSource {
    pub fn new(env: AndroidEnv, user: SkipSet, procs: Box<dyn Processes>) -> Self {
        AndroidSource { env, user, procs, mode: delete::Mode::Permanent }
    }

    pub fn with_mode(self, mode: delete::Mode) -> Self {
        AndroidSource { mode, ..self }
    }

    pub fn standard(settings: &Settings) -> Self {
        AndroidSource::new(
            AndroidEnv::from_process(),
            SkipSet::user_only(&settings.path_exclusions, &settings.name_exclusions),
            Box::new(SystemProcesses),
        )
    }

    /// The checks every row gets that need no measurement (as caches).
    fn assess(&self, path: &Path) -> Result<(), String> {
        match platform::is_reparse(path) {
            Ok(false) => {}
            Ok(true) => return Err("Is a link or cloud folder".into()),
            Err(_) => return Err("Can't be read".into()),
        }
        if !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
            return Err("Not a folder".into());
        }
        safety::no_links_on_path(path).map_err(String::from)?;
        let normalized = try_norm(path).map_err(|_| "Path can't be read".to_string())?;
        if on_network(&normalized) {
            return Err("On a network drive".into());
        }
        if self.user.skips_path(&normalized) || self.user.skips_any_name(&normalized) {
            return Err("Excluded by you".into());
        }
        Ok(())
    }

    /// Every row, assessed, from the environment and the disk as they are now.
    fn find(&self) -> Vec<Found> {
        let procs = self.procs.snapshot();
        let emulator = match &procs {
            Ok(list) => list.iter().any(is_emulator).then_some("An emulator is running; close it and rescan"),
            Err(_) => Some("Can't check whether an emulator is running"),
        };
        let sdk = self.env.sdk_dir();
        let mut out = Vec::new();

        if let Some(avd_dir) = self.env.avd_dir() {
            let scan = scan_avds(&avd_dir, sdk.as_deref());
            let same_name = |name: &str| scan.rows.iter().filter(|r| r.name.eq_ignore_ascii_case(name)).count() > 1;
            for row in &scan.rows {
                let assessed = self.assess(&row.folder).and_then(|()| {
                    if let Some(r) = emulator {
                        return Err(r.into());
                    }
                    if row.inis.len() > 1 {
                        return Err("Several emulators point at this folder".into());
                    }
                    if same_name(&row.name) {
                        return Err("Two emulators have this name".into());
                    }
                    if !plain_name(&row.name) {
                        return Err("Sweep can't tell which emulator this is".into());
                    }
                    match has_lock(&row.folder) {
                        Ok(false) => Ok(()),
                        Ok(true) => Err("Emulator may be running (lock files present); close it and rescan".into()),
                        Err(_) => Err("Can't be read".into()),
                    }
                });
                out.push(Found {
                    id: format!("{AVD_PREFIX}{}", row.name),
                    path: row.folder.clone(),
                    label: row.name.clone(),
                    assessed,
                    inis: row.inis.clone(),
                });
            }
            if let (Some(sdk), Some(used), false) = (&sdk, &scan.used, self.env.other_avd_homes()) {
                for (rel, path) in system_images(sdk) {
                    // Offered only if Sweep can tell, by canonical path, that
                    // no emulator names it.
                    match canon_key(&path) {
                        Ok(Some(k)) if !used.contains(&k) => {}
                        _ => continue,
                    }
                    let assessed = self.assess(&path).and_then(|()| emulator.map_or(Ok(()), |r| Err(r.into())));
                    out.push(Found {
                        id: format!("{IMAGE_PREFIX}{rel}"),
                        label: format!("System image {}", rel.replace('/', " · ")),
                        path,
                        assessed,
                        inis: vec![],
                    });
                }
            }
        }

        if let Some(sdk) = &sdk {
            let tools = sdk.join("build-tools");
            if let Some(names) = subdirs(&tools) {
                let busy = gradle_busy(&procs);
                for v in old_build_tools(&names) {
                    let path = tools.join(&v);
                    let assessed = self.assess(&path).and_then(|()| busy.map_or(Ok(()), |r| Err(r.into())));
                    out.push(Found {
                        id: format!("{TOOLS_PREFIX}{v}"),
                        label: format!("Build-tools {v}"),
                        path,
                        assessed,
                        inis: vec![],
                    });
                }
            }
        }
        out
    }
}

/// `system-images\<api>\<tag>\<abi>` folders that are images: they hold a
/// package file and neither level above does (spec layout only).
fn system_images(sdk: &Path) -> Vec<(String, PathBuf)> {
    let root = sdk.join("system-images");
    let mut out = Vec::new();
    for api in subdirs(&root).unwrap_or_default().into_iter().filter(|n| plain_name(n)) {
        let api_dir = root.join(&api);
        if holds_package(&api_dir) {
            continue;
        }
        for tag in subdirs(&api_dir).unwrap_or_default().into_iter().filter(|n| plain_name(n)) {
            let tag_dir = api_dir.join(&tag);
            if holds_package(&tag_dir) {
                continue;
            }
            for abi in subdirs(&tag_dir).unwrap_or_default().into_iter().filter(|n| plain_name(n)) {
                let dir = tag_dir.join(&abi);
                if holds_package(&dir) {
                    out.push((format!("{api}/{tag}/{abi}"), dir));
                }
            }
        }
    }
    out
}

fn candidate(f: Found, ctx: &ScanCtx) -> Candidate {
    // Only an eligible row gets a canonical folder (as caches): a refused
    // one may be a link and must never hide a real row.
    let canonical = match &f.assessed {
        Ok(()) => fs::canonicalize(&f.path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        Err(_) => String::new(),
    };
    let mut c = Candidate {
        id: f.id,
        kind: CandidateKind::Android,
        path: f.path.to_string_lossy().into_owned(),
        folder: f.label,
        project: GROUP.into(),
        size: None,
        badge: GitBadge::NotApplicable,
        last_touched: None,
        eligible: f.assessed.is_ok(),
        reason: f.assessed.err(),
        note: None,
        pre_ticked: false,
        tick_reason: None,
        canonical,
        docker: None,
    };
    defaults::apply_tick(&mut c, ctx.now, ctx.age_days);
    c
}

/// Spec: AVDs, system images and build-tools are never pre-ticked.
pub fn tick_decision(c: &Candidate) -> Result<(), String> {
    let id = c.id.as_str();
    Err(if id.starts_with(AVD_PREFIX) {
        "An emulator's data and settings"
    } else if id.starts_with(IMAGE_PREFIX) {
        "Not used by any emulator; a project may still need it"
    } else if id.starts_with(TOOLS_PREFIX) {
        "Projects may pin this version (buildToolsVersion)"
    } else {
        "Not an Android item Sweep knows"
    }
    .into())
}

/// After measuring: as caches, never a folder with unreadable parts or a
/// repository inside. Links inside are fine: Sweep's own delete never
/// follows them, and no tool runs.
fn refusal(m: &Measured) -> Option<&'static str> {
    if m.unreadable > 0 {
        Some("Part of it can't be read")
    } else if m.has_git {
        Some("Contains a git repository")
    } else {
        None
    }
}

impl AndroidSource {
    fn clean_android(&self, c: &Candidate, dry_run: bool) -> CleanOutcome {
        let skipped = |r: &str| CleanOutcome::Skipped { reason: r.to_string() };
        if !c.eligible {
            return skipped("Not eligible");
        }
        // Re-found from the environment and the disk now, by the same rules.
        let Some(f) = self.find().into_iter().find(|f| f.id == c.id) else {
            return skipped("No longer offered (gone, now in use, or now the newest)");
        };
        if !f.path.as_os_str().eq_ignore_ascii_case(Path::new(&c.path).as_os_str()) {
            return skipped("Location changed since the scan");
        }
        if let Err(reason) = f.assessed {
            return CleanOutcome::Skipped { reason };
        }
        let path = f.path.as_path();
        if let Err(r) = safety::still_same_folder(path, &c.canonical) {
            return skipped(r);
        }
        let Some(m) = size::measure_alone(path) else {
            return skipped("Can't be read right now");
        };
        if let Some(r) = refusal(&m) {
            return skipped(r);
        }
        // The checks above take a while: re-check right before acting.
        if let Err(r) = safety::still_same_folder(path, &c.canonical) {
            return skipped(r);
        }
        if dry_run {
            return CleanOutcome::DryRun { bytes: m.bytes, note: None };
        }
        // Where the folder is, as a key that still works once it's gone.
        let place = place_key(path);
        let outcome = delete::moved_aside(path, m.bytes, self.mode);
        // An emulator's `.ini` goes once its folder has left its place (a
        // partial delete moved it aside too), if the `.ini` still names it.
        let gone = fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound);
        // Only when the folder really went (not refused and put back aside).
        let went = matches!(
            outcome,
            CleanOutcome::Freed { .. }
                | CleanOutcome::Partial { .. }
                | CleanOutcome::Recycled { .. }
                | CleanOutcome::PartlyRecycled { .. }
        );
        if !gone || !went || place.is_none() {
            return outcome;
        }
        let mut left = Vec::new();
        for ini in &f.inis {
            let still_ours = self.env.avd_dir().is_some_and(|dir| {
                is_plain_file(ini) && ini_target(ini, &dir).and_then(|t| place_key(&t)) == place
            });
            if !still_ours {
                continue;
            }
            let removed = match self.mode {
                delete::Mode::Permanent => fs::remove_file(ini).is_ok(),
                delete::Mode::Recycle => matches!(delete::recycle(ini, 0), CleanOutcome::Recycled { .. }),
            };
            if !removed {
                left.push(ini.display().to_string());
            }
        }
        match (outcome, left.is_empty()) {
            (o, true) => o,
            (CleanOutcome::Freed { bytes } | CleanOutcome::Partial { freed: bytes, .. }, false) => CleanOutcome::Partial {
                freed: bytes,
                reason: format!("The emulator's settings file couldn't be removed: {}", left.join(", ")),
            },
            (CleanOutcome::Recycled { bytes } | CleanOutcome::PartlyRecycled { bytes, .. }, false) => {
                CleanOutcome::PartlyRecycled {
                    bytes,
                    reason: format!("The emulator's settings file couldn't be moved: {}", left.join(", ")),
                }
            }
            (o, false) => o,
        }
    }
}

impl Source for AndroidSource {
    fn kind(&self) -> CandidateKind {
        CandidateKind::Android
    }

    fn detect(&self, ctx: &ScanCtx, found: &(dyn Fn(Candidate) + Sync)) {
        if ctx.cancel.load(Ordering::Relaxed) {
            return;
        }
        for f in self.find() {
            found(candidate(f, ctx));
        }
    }

    fn after_measure(&self, _c: &mut Candidate, m: &Measured, _: i64, _: u32) -> Option<&'static str> {
        refusal(m)
    }

    fn excluded_now(&self, c: &Candidate) -> bool {
        let p = norm(Path::new(&c.path));
        self.user.skips_path(&p) || self.user.skips_any_name(&p)
    }

    fn clean(&self, c: &Candidate, dry_run: bool) -> CleanOutcome {
        self.clean_android(c, dry_run)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::project::WalkStats;
    use crate::testutil::{junction, tmp, write};
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    // ------------------------------------------------------------ helpers

    #[test]
    fn locations_follow_the_spec_order() {
        let env = |pairs: &[(&str, &str)]| {
            let m: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            AndroidEnv::from_vars(move |k| m.get(k).map(OsString::from))
        };
        let base = [("USERPROFILE", r"C:\Users\me"), ("LOCALAPPDATA", r"C:\Users\me\AppData\Local")];
        let e = env(&base);
        assert_eq!(e.avd_dir(), Some(PathBuf::from(r"C:\Users\me\.android\avd")));
        assert_eq!(e.sdk_dir(), Some(PathBuf::from(r"C:\Users\me\AppData\Local\Android\Sdk")));

        let e = env(&[&base[..], &[("ANDROID_USER_HOME", r"D:\droid")]].concat());
        assert_eq!(e.avd_dir(), Some(PathBuf::from(r"D:\droid\avd")));
        let e = env(&[&base[..], &[("ANDROID_USER_HOME", r"D:\droid"), ("ANDROID_AVD_HOME", r"E:\avds")]].concat());
        assert_eq!(e.avd_dir(), Some(PathBuf::from(r"E:\avds")));

        let e = env(&[&base[..], &[("ANDROID_SDK_ROOT", r"D:\sdk")]].concat());
        assert_eq!(e.sdk_dir(), Some(PathBuf::from(r"D:\sdk")));
        let e = env(&[&base[..], &[("ANDROID_SDK_ROOT", r"D:\sdk"), ("ANDROID_HOME", r"d:\SDK")]].concat());
        assert_eq!(e.sdk_dir(), Some(PathBuf::from(r"d:\SDK")), "same folder, any case");
        let e = env(&[&base[..], &[("ANDROID_SDK_ROOT", r"D:\sdk"), ("ANDROID_HOME", r"E:\sdk")]].concat());
        assert_eq!(e.sdk_dir(), None, "two different SDKs: none");

        // Empty is unset; an unusable chosen base disables the area, with no
        // fallback to the next variable.
        let e = env(&[&base[..], &[("ANDROID_AVD_HOME", "")]].concat());
        assert_eq!(e.avd_dir(), Some(PathBuf::from(r"C:\Users\me\.android\avd")));
        for bad in [r"C:\", r"\\host\share\avd", r"avd", r"C:\x\..\y"] {
            let e = env(&[&base[..], &[("ANDROID_AVD_HOME", bad), ("ANDROID_HOME", bad)]].concat());
            assert_eq!((e.avd_dir(), e.sdk_dir()), (None, None), "{bad}");
        }
    }

    #[test]
    fn versions_order_like_the_sdk() {
        let v = |s: &str| parse_version(s).unwrap_or_else(|| panic!("{s}"));
        assert!(v("36.0.0") > v("35.0.0"));
        assert!(v("30.0.10") > v("30.0.9"));
        assert!(v("34.0.0") > v("34.0.0-rc3"));
        assert!(v("34.0.0-rc3") > v("34.0.0-rc1"));
        assert_eq!(v("35.0"), v("35.0.0"));
        for bad in ["", "android-4.4W", "35.0.0-beta1", "35..0", "1.2.3.4.5", "35.0.0-rc", "v35"] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn old_build_tools_keep_the_newest_release_and_anything_newer() {
        assert_eq!(old_build_tools(&names(&["35.0.0", "36.0.0"])), ["35.0.0"]);
        assert!(old_build_tools(&names(&["36.0.0"])).is_empty());
        assert!(old_build_tools(&names(&[])).is_empty());
        assert_eq!(old_build_tools(&names(&["34.0.0", "35.0.0", "36.1.0-rc1"])), ["34.0.0"], "a newer rc keeps 35");
        assert_eq!(old_build_tools(&names(&["33.0.0-rc1", "33.0.0-rc2"])), ["33.0.0-rc1"], "no release: newest kept");
        assert_eq!(old_build_tools(&names(&["30.0.0", "30.0", "34.0.0"])), Vec::<String>::new(), "same version twice: neither");
        assert_eq!(old_build_tools(&names(&["android-4.4W", "30.0.0", "34.0.0"])), ["30.0.0"]);
    }

    #[test]
    fn plain_names_only() {
        for ok in ["Pixel_7_API_34", "35.0.0", "google_apis", "x86_64", "android-34", "_x"] {
            assert!(plain_name(ok), "{ok}");
        }
        for bad in ["", "-n", ".x", "a b", "a..b", r"a\b", "a/b", "Pixel:1"] {
            assert!(!plain_name(bad), "{bad}");
        }
    }

    #[test]
    fn images_in_use_are_read_from_config() {
        let sdk = Path::new(r"C:\Sdk");
        let cfg = |t: &str| ini_values(t);
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(
            images_used(&cfg("image.sysdir.1=system-images\\android-34\\google_apis\\x86_64\\\n"), sdk),
            Some(vec![p(r"C:\Sdk\system-images\android-34\google_apis\x86_64")])
        );
        assert_eq!(
            images_used(&cfg("image.sysdir.1 = system-images/android-34/default/x86_64/\r\nimage.sysdir.2=D:\\other\\img\n"), sdk),
            Some(vec![p(r"C:\Sdk\system-images\android-34\default\x86_64"), p(r"D:\other\img")])
        );
        assert_eq!(
            images_used(&cfg("target=android-30\ntag.id=google_apis\nabi.type=x86\n"), sdk),
            Some(vec![p(r"C:\Sdk\system-images\android-30\google_apis\x86")]),
            "derived when no sysdir is written"
        );
        assert_eq!(images_used(&cfg("hw.ramSize=2048\n"), sdk), None, "can't tell: unsure");
        assert_eq!(images_used(&cfg("target=Google Inc.:Google APIs:30\ntag.id=x\nabi.type=y\n"), sdk), None);
        for odd in [r"system-images\.\a\b\c", r"..\Sdk\system-images\a\b\c", r"\system-images\a\b\c", r"C:system-images\a"] {
            assert_eq!(images_used(&cfg(&format!("image.sysdir.1={odd}\n")), sdk), None, "{odd}");
        }
    }

    #[test]
    fn locks_are_files_or_folders_named_lock() {
        let (_t, root) = tmp();
        let a = root.join("a.avd");
        write(&a.join("config.ini"), 1);
        assert!(!has_lock(&a).unwrap());
        write(&a.join("hardware-qemu.ini.lock"), 1);
        assert!(has_lock(&a).unwrap());
        let b = root.join("b.avd");
        fs::create_dir_all(b.join("multiinstance.lock")).unwrap();
        assert!(has_lock(&b).unwrap());
        assert!(has_lock(&root.join("missing.avd")).is_err());
    }

    // ------------------------------------------------------------- source

    struct Procs(Mutex<Result<Vec<ProcInfo>, String>>);
    impl Processes for Procs {
        fn snapshot(&self) -> Result<Vec<ProcInfo>, String> {
            self.0.lock().unwrap().clone()
        }
    }

    fn quiet() -> Procs {
        Procs(Mutex::new(Ok(vec![])))
    }

    fn running(name: &str, cmd: &str) -> Procs {
        Procs(Mutex::new(Ok(vec![ProcInfo { name: name.into(), cmd: Some(cmd.into()) }])))
    }

    /// `root\home\.android\avd` and `root\Local\Android\Sdk`.
    fn env_at(root: &Path) -> AndroidEnv {
        AndroidEnv {
            user_profile: Some(root.join("home")),
            local_app_data: Some(root.join("Local")),
            ..AndroidEnv::default()
        }
    }

    fn sdk(root: &Path) -> PathBuf {
        root.join("Local").join("Android").join("Sdk")
    }

    fn avd_dir(root: &Path) -> PathBuf {
        root.join("home").join(".android").join("avd")
    }

    fn image(root: &Path, api: &str, tag: &str, abi: &str) -> PathBuf {
        let d = sdk(root).join("system-images").join(api).join(tag).join(abi);
        write(&d.join("source.properties"), 10);
        write(&d.join("system.img"), 5000);
        d
    }

    /// An AVD `name` whose folder is `folder.avd`, using `image`.
    fn avd(root: &Path, name: &str, folder: &str, sysdir: &str) -> PathBuf {
        let dir = avd_dir(root);
        let f = dir.join(format!("{folder}.avd"));
        fs::create_dir_all(&f).unwrap();
        fs::write(f.join("config.ini"), format!("image.sysdir.1={sysdir}\n")).unwrap();
        write(&f.join("userdata-qemu.img"), 3000);
        fs::write(dir.join(format!("{name}.ini")), format!("avd.ini.encoding=UTF-8\npath={}\npath.rel=avd\\{folder}.avd\n", f.display())).unwrap();
        f
    }

    fn tools(root: &Path, versions: &[&str]) {
        for v in versions {
            write(&sdk(root).join("build-tools").join(v).join("aapt.exe"), 100);
        }
    }

    fn source_with(root: &Path, procs: Procs, user: SkipSet) -> AndroidSource {
        AndroidSource::new(env_at(root), user, Box::new(procs))
    }

    fn source(root: &Path) -> AndroidSource {
        source_with(root, quiet(), SkipSet::user_only(&[], &[]))
    }

    fn detect(src: &AndroidSource) -> Vec<Candidate> {
        let stats = WalkStats::default();
        let cancel = AtomicBool::new(false);
        let ctx = ScanCtx { now: 0, age_days: 30, cancel: &cancel, stats: &stats };
        let out = Mutex::new(Vec::new());
        src.detect(&ctx, &|c| out.lock().unwrap().push(c));
        let mut v = out.into_inner().unwrap();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }

    fn ids(v: &[Candidate]) -> Vec<&str> {
        v.iter().map(|c| c.id.as_str()).collect()
    }

    fn row<'a>(v: &'a [Candidate], id: &str) -> &'a Candidate {
        v.iter().find(|c| c.id == id).unwrap_or_else(|| panic!("{id} in {:?}", ids(v)))
    }

    #[test]
    fn the_owners_machine_shape_offers_the_old_build_tools_only() {
        let (_t, root) = tmp();
        tools(&root, &["35.0.0", "36.0.0"]);
        fs::create_dir_all(sdk(&root).join("platforms").join("android-36")).unwrap();
        let rows = detect(&source(&root));
        assert_eq!(ids(&rows), ["android:build-tools:35.0.0"]);
        let c = &rows[0];
        assert_eq!(c.kind, CandidateKind::Android);
        assert!(c.eligible && !c.pre_ticked);
        assert_eq!(c.tick_reason.as_deref(), Some("Projects may pin this version (buildToolsVersion)"));
        assert_eq!(c.folder, "Build-tools 35.0.0");
        assert!(!c.canonical.is_empty());
    }

    #[test]
    fn avds_are_named_by_their_ini_and_unused_images_offered() {
        let (_t, root) = tmp();
        image(&root, "android-34", "google_apis", "x86_64");
        image(&root, "android-30", "default", "x86");
        // Renamed in Android Studio: the .ini is "My_Phone", the folder kept its old name.
        avd(&root, "My_Phone", "Pixel_3a", r"system-images\android-34\google_apis\x86_64\");
        let rows = detect(&source(&root));
        assert_eq!(ids(&rows), ["android:avd:My_Phone", "android:system-image:android-30/default/x86"]);
        let a = row(&rows, "android:avd:My_Phone");
        assert!(a.eligible && !a.pre_ticked);
        assert!(a.path.ends_with("Pixel_3a.avd"));
        assert_eq!(a.tick_reason.as_deref(), Some("An emulator's data and settings"));
        assert!(!row(&rows, "android:system-image:android-30/default/x86").pre_ticked);
    }

    #[test]
    fn an_avd_elsewhere_still_counts_for_images_but_is_not_offered() {
        let (_t, root) = tmp();
        image(&root, "android-34", "google_apis", "x86_64");
        let outside = root.join("D").join("x.avd");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("config.ini"), "image.sysdir.1=system-images\\android-34\\google_apis\\x86_64\\\n").unwrap();
        fs::create_dir_all(avd_dir(&root)).unwrap();
        fs::write(avd_dir(&root).join("x.ini"), format!("path={}\n", outside.display())).unwrap();
        assert!(detect(&source(&root)).is_empty(), "the image is in use; the AVD is outside the AVD dir");
    }

    #[test]
    fn unsure_about_any_emulator_means_no_image_rows() {
        type Setup = fn(&Path);
        let cases: [(&str, Setup); 4] = [
            ("no AVD dir", |_| {}),
            ("an .ini whose folder is gone", |root| {
                fs::create_dir_all(avd_dir(root)).unwrap();
                fs::write(avd_dir(root).join("gone.ini"), format!("path={}\n", root.join("nowhere.avd").display())).unwrap();
            }),
            ("a config.ini that can't be read", |root| {
                let f = avd_dir(root).join("odd.avd");
                fs::create_dir_all(f.join("config.ini")).unwrap();
                fs::write(avd_dir(root).join("odd.ini"), format!("path={}\n", f.display())).unwrap();
            }),
            ("a config.ini that names no image", |root| {
                let f = avd_dir(root).join("bare.avd");
                fs::create_dir_all(&f).unwrap();
                fs::write(f.join("config.ini"), "hw.ramSize=2048\n").unwrap();
            }),
        ];
        for (what, setup) in cases {
            let (_t, root) = tmp();
            image(&root, "android-30", "default", "x86");
            setup(&root);
            let rows = detect(&source(&root));
            assert!(!rows.iter().any(|c| c.id.starts_with(IMAGE_PREFIX)), "{what}: {:?}", ids(&rows));
        }
    }

    #[test]
    fn other_avd_homes_mean_no_image_rows() {
        let (_t, root) = tmp();
        image(&root, "android-30", "default", "x86");
        fs::create_dir_all(avd_dir(&root)).unwrap();
        for var in ["prefs", "sdk_home"] {
            let mut env = env_at(&root);
            match var {
                "prefs" => env.prefs_root = Some(root.join("prefs")),
                _ => env.sdk_home = Some(root.join("sdkhome")),
            }
            let src = AndroidSource::new(env, SkipSet::user_only(&[], &[]), Box::new(quiet()));
            assert!(detect(&src).is_empty(), "{var}");
        }
        assert_eq!(ids(&detect(&source(&root))), ["android:system-image:android-30/default/x86"]);
    }

    #[test]
    fn only_real_image_folders_are_images() {
        let (_t, root) = tmp();
        fs::create_dir_all(avd_dir(&root)).unwrap();
        // Old two-level layout: the image is at <api>\<abi>; its subfolder isn't an image.
        let old = sdk(&root).join("system-images").join("android-17").join("armeabi-v7a");
        write(&old.join("source.properties"), 1);
        write(&old.join("data").join("x").join("source.properties"), 1);
        // A folder three levels down without a package file.
        fs::create_dir_all(sdk(&root).join("system-images").join("a").join("b").join("c")).unwrap();
        assert!(detect(&source(&root)).is_empty());
    }

    #[test]
    fn shared_locked_and_running_avds_are_refused() {
        let (_t, root) = tmp();
        let f = avd(&root, "a", "a", "x");
        fs::write(avd_dir(&root).join("b.ini"), format!("path={}\n", f.display())).unwrap();
        let rows = detect(&source(&root));
        let c = rows.iter().find(|c| c.id.starts_with(AVD_PREFIX)).unwrap();
        assert_eq!(c.reason.as_deref(), Some("Several emulators point at this folder"));
        assert_eq!(c.canonical, "", "a refused row has no folder key");

        let (_t, root) = tmp();
        let f = avd(&root, "a", "a", "x");
        write(&f.join("hardware-qemu.ini.lock"), 1);
        let rows = detect(&source(&root));
        assert_eq!(
            row(&rows, "android:avd:a").reason.as_deref(),
            Some("Emulator may be running (lock files present); close it and rescan")
        );

        let (_t, root) = tmp();
        avd(&root, "a", "a", "x");
        image(&root, "android-30", "default", "x86");
        let rows = detect(&source_with(&root, running("qemu-system-x86_64.exe", "qemu"), SkipSet::user_only(&[], &[])));
        assert!(rows.iter().all(|c| !c.eligible && c.reason.as_deref() == Some("An emulator is running; close it and rescan")));
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn an_orphan_avd_folder_is_offered_by_its_folder_name() {
        let (_t, root) = tmp();
        let f = avd_dir(&root).join("Old.avd");
        fs::create_dir_all(&f).unwrap();
        fs::write(f.join("config.ini"), "image.sysdir.1=system-images\\x\\y\\z\\\n").unwrap();
        // A folder without config.ini isn't an AVD.
        fs::create_dir_all(avd_dir(&root).join("Notes.avd")).unwrap();
        assert_eq!(ids(&detect(&source(&root))), ["android:avd:Old"]);
    }

    #[test]
    fn exclusions_gradle_and_links_refuse() {
        let (_t, root) = tmp();
        tools(&root, &["35.0.0", "36.0.0"]);
        let tools_dir = sdk(&root).join("build-tools").join("35.0.0");
        let user = SkipSet::user_only(&[tools_dir.to_string_lossy().into_owned()], &[]);
        let rows = detect(&source_with(&root, quiet(), user));
        assert_eq!(rows[0].reason.as_deref(), Some("Excluded by you"));

        let rows = detect(&source_with(&root, running("java.exe", "org.gradle.launcher.daemon.bootstrap.GradleDaemon"), SkipSet::user_only(&[], &[])));
        assert_eq!(rows[0].reason.as_deref(), Some("A Gradle daemon is running"));

        let (_t, root) = tmp();
        tools(&root, &["36.0.0"]);
        let real = root.join("real-35");
        write(&real.join("aapt.exe"), 1);
        junction(&sdk(&root).join("build-tools").join("35.0.0"), &real);
        assert!(detect(&source(&root)).is_empty(), "a linked version folder is not even listed");
    }

    #[test]
    fn a_cancelled_scan_finds_nothing() {
        let (_t, root) = tmp();
        tools(&root, &["35.0.0", "36.0.0"]);
        let stats = WalkStats::default();
        let cancel = AtomicBool::new(true);
        let ctx = ScanCtx { now: 0, age_days: 30, cancel: &cancel, stats: &stats };
        source(&root).detect(&ctx, &|_| panic!("nothing found"));
    }

    // -------------------------------------------------------------- clean

    /// A row as a real scan leaves it: detected, then measured.
    fn scanned(src: &AndroidSource, id: &str) -> Candidate {
        let mut c = detect(src).into_iter().find(|c| c.id == id).unwrap_or_else(|| panic!("{id}"));
        let m = size::measure_alone(Path::new(&c.path)).unwrap();
        c.size = Some(m.bytes);
        assert_eq!(src.after_measure(&mut c, &m, 0, 30), None);
        c
    }

    #[test]
    fn build_tools_and_images_are_deleted_moved_aside() {
        let (_t, root) = tmp();
        tools(&root, &["35.0.0", "36.0.0"]);
        let img = image(&root, "android-30", "default", "x86");
        fs::create_dir_all(avd_dir(&root)).unwrap();
        let src = source(&root);
        for id in ["android:build-tools:35.0.0", "android:system-image:android-30/default/x86"] {
            let c = scanned(&src, id);
            assert!(matches!(src.clean(&c, false), CleanOutcome::Freed { .. }), "{id}");
            assert!(!Path::new(&c.path).exists(), "{id}");
        }
        assert!(!img.exists());
        assert!(sdk(&root).join("build-tools").join("36.0.0").exists(), "the newest stays");
        let left: Vec<_> = fs::read_dir(sdk(&root).join("build-tools")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["36.0.0"], "nothing left beside it");
    }

    #[test]
    fn an_avd_goes_with_its_ini_and_only_its_ini() {
        let (_t, root) = tmp();
        let f = avd(&root, "My_Phone", "Pixel_3a", "x");
        let other = avd(&root, "Other", "Other", "x");
        let src = source(&root);
        let c = scanned(&src, "android:avd:My_Phone");
        assert!(matches!(src.clean(&c, false), CleanOutcome::Freed { .. }));
        assert!(!f.exists());
        assert!(!avd_dir(&root).join("My_Phone.ini").exists());
        assert!(other.exists() && avd_dir(&root).join("Other.ini").exists());
    }

    #[test]
    fn re_checks_skip_without_deleting() {
        // A lock appeared.
        let (_t, root) = tmp();
        let f = avd(&root, "a", "a", "x");
        let src = source(&root);
        let c = scanned(&src, "android:avd:a");
        write(&f.join("multiinstance.lock"), 1);
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(f.exists());

        // The image is in use now.
        let (_t, root) = tmp();
        let img = image(&root, "android-30", "default", "x86");
        fs::create_dir_all(avd_dir(&root)).unwrap();
        let src = source(&root);
        let c = scanned(&src, "android:system-image:android-30/default/x86");
        avd(&root, "n", "n", r"system-images\android-30\default\x86");
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(img.exists());

        // The newest went: 35 is the newest now.
        let (_t, root) = tmp();
        tools(&root, &["35.0.0", "36.0.0"]);
        let src = source(&root);
        let c = scanned(&src, "android:build-tools:35.0.0");
        fs::remove_dir_all(sdk(&root).join("build-tools").join("36.0.0")).unwrap();
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(Path::new(&c.path).exists());

        // The location moved (environment changed).
        let (_t, root) = tmp();
        tools(&root, &["35.0.0", "36.0.0"]);
        let c = scanned(&source(&root), "android:build-tools:35.0.0");
        let (_t2, other) = tmp();
        tools(&other, &["35.0.0", "36.0.0"]);
        let moved = source(&other);
        assert!(matches!(moved.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(Path::new(&c.path).exists());

        // Swapped for a junction since the scan.
        let (_t, root) = tmp();
        tools(&root, &["35.0.0", "36.0.0"]);
        let src = source(&root);
        let c = scanned(&src, "android:build-tools:35.0.0");
        let p = PathBuf::from(&c.path);
        fs::remove_dir_all(&p).unwrap();
        let elsewhere = root.join("elsewhere");
        write(&elsewhere.join("keep.bin"), 10);
        junction(&p, &elsewhere);
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(elsewhere.join("keep.bin").exists());

        // A Gradle daemon started.
        let (_t, root) = tmp();
        tools(&root, &["35.0.0", "36.0.0"]);
        let procs = Procs(Mutex::new(Ok(vec![])));
        let src = AndroidSource::new(env_at(&root), SkipSet::user_only(&[], &[]), Box::new(procs));
        let c = scanned(&src, "android:build-tools:35.0.0");
        let busy = AndroidSource::new(
            env_at(&root),
            SkipSet::user_only(&[], &[]),
            Box::new(running("java.exe", "org.gradle.launcher.daemon.bootstrap.GradleDaemon")),
        );
        assert!(matches!(busy.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(Path::new(&c.path).exists());
    }

    #[test]
    fn a_repository_inside_refuses() {
        let (_t, root) = tmp();
        tools(&root, &["35.0.0", "36.0.0"]);
        write(&sdk(&root).join("build-tools").join("35.0.0").join(".git").join("HEAD"), 1);
        let src = source(&root);
        let mut c = detect(&src).remove(0);
        let m = size::measure_alone(Path::new(&c.path)).unwrap();
        assert_eq!(src.after_measure(&mut c, &m, 0, 30), Some("Contains a git repository"));
    }

    #[test]
    fn a_dry_run_or_a_refused_row_deletes_nothing() {
        let (_t, root) = tmp();
        tools(&root, &["35.0.0", "36.0.0"]);
        let src = source(&root);
        let c = scanned(&src, "android:build-tools:35.0.0");
        assert!(matches!(src.clean(&c, true), CleanOutcome::DryRun { bytes, .. } if bytes > 0));
        assert!(Path::new(&c.path).exists());
        let mut refused = c.clone();
        refused.eligible = false;
        assert!(matches!(src.clean(&refused, false), CleanOutcome::Skipped { .. }));
        assert!(Path::new(&c.path).exists());
    }

    #[test]
    fn an_image_named_another_way_is_still_in_use() {
        // The AVD names its image by an 8.3 absolute path: still the same folder.
        let (_t, root) = tmp();
        let img = image(&root, "android-34", "google_apis", "x86_64");
        let short = crate::testutil::short_path(&img);
        assert_ne!(short, img, "setup: an 8.3 form exists");
        avd(&root, "a", "a", &short.to_string_lossy());
        let rows = detect(&source(&root));
        assert!(!rows.iter().any(|c| c.id.starts_with(IMAGE_PREFIX)), "{:?}", ids(&rows));

        // Upper case and forward slashes, relative.
        let (_t, root) = tmp();
        image(&root, "android-34", "google_apis", "x86_64");
        avd(&root, "a", "a", "SYSTEM-IMAGES/ANDROID-34/GOOGLE_APIS/X86_64/");
        assert!(!detect(&source(&root)).iter().any(|c| c.id.starts_with(IMAGE_PREFIX)));
    }

    #[test]
    fn an_ini_naming_the_folder_another_way_still_counts() {
        let (_t, root) = tmp();
        let f = avd(&root, "a", "a", "x");
        let short = crate::testutil::short_path(&f);
        fs::write(avd_dir(&root).join("b.ini"), format!("path={}\n", short.display())).unwrap();
        let rows = detect(&source(&root));
        let c = rows.iter().find(|c| c.id.starts_with(AVD_PREFIX)).unwrap();
        assert_eq!(c.reason.as_deref(), Some("Several emulators point at this folder"));
    }

    #[test]
    fn two_emulators_with_one_name_are_both_refused() {
        // An orphan folder "A" and an emulator renamed to "A" whose folder is B.
        let (_t, root) = tmp();
        let a = avd_dir(&root).join("A.avd");
        fs::create_dir_all(&a).unwrap();
        fs::write(a.join("config.ini"), "image.sysdir.1=x\n").unwrap();
        let b = avd_dir(&root).join("B.avd");
        fs::create_dir_all(&b).unwrap();
        fs::write(b.join("config.ini"), "image.sysdir.1=x\n").unwrap();
        fs::write(avd_dir(&root).join("A.ini"), format!("path={}\n", b.display())).unwrap();
        let rows = detect(&source(&root));
        let avds: Vec<_> = rows.iter().filter(|c| c.id.starts_with(AVD_PREFIX)).collect();
        assert_eq!(avds.len(), 2);
        assert!(avds.iter().all(|c| !c.eligible && c.reason.as_deref() == Some("Two emulators have this name")));
    }

    #[test]
    fn the_emulator_home_variable_means_no_image_rows() {
        let (_t, root) = tmp();
        image(&root, "android-30", "default", "x86");
        fs::create_dir_all(avd_dir(&root)).unwrap();
        let env = AndroidEnv { emulator_home: Some(root.join("emu")), ..env_at(&root) };
        let src = AndroidSource::new(env, SkipSet::user_only(&[], &[]), Box::new(quiet()));
        assert!(detect(&src).is_empty());
    }

    #[test]
    fn a_relative_ini_path_is_unsure() {
        let (_t, root) = tmp();
        image(&root, "android-30", "default", "x86");
        fs::create_dir_all(avd_dir(&root)).unwrap();
        fs::write(avd_dir(&root).join("r.ini"), "path=r.avd\n").unwrap();
        assert!(!detect(&source(&root)).iter().any(|c| c.id.starts_with(IMAGE_PREFIX)));
    }

    #[test]
    fn an_avd_and_its_image_go_together() {
        let (_t, root) = tmp();
        let img = image(&root, "android-30", "default", "x86");
        let f = avd(&root, "a", "a", r"system-images\android-30\default\x86");
        let src = source(&root);
        let c = scanned(&src, "android:avd:a");
        assert!(!detect(&src).iter().any(|c| c.id.starts_with(IMAGE_PREFIX)), "in use before");
        assert!(matches!(src.clean(&c, false), CleanOutcome::Freed { .. }));
        assert!(!f.exists());
        let image_row = scanned(&src, "android:system-image:android-30/default/x86");
        assert!(matches!(src.clean(&image_row, false), CleanOutcome::Freed { .. }));
        assert!(!img.exists());
    }

    #[test]
    fn recycle_mode_sends_an_avd_and_its_ini_to_the_bin() {
        let (_t, root) = tmp();
        fs::create_dir_all(root.join("fake-recycle-bin")).unwrap();
        let f = avd(&root, "a", "a", "x");
        let src = source(&root).with_mode(delete::Mode::Recycle);
        let c = scanned(&src, "android:avd:a");
        assert!(matches!(src.clean(&c, false), CleanOutcome::Recycled { .. }));
        assert!(!f.exists() && !avd_dir(&root).join("a.ini").exists());
        assert_eq!(fs::read_dir(root.join("fake-recycle-bin")).unwrap().count(), 2, "folder and .ini");
    }

    #[test]
    fn an_avd_the_bin_refuses_stays_whole_with_its_ini() {
        let (_t, root) = tmp();
        fs::create_dir_all(root.join("fake-recycle-bin")).unwrap();
        let f = avd(&root, "a", "a", "x");
        write(&f.join("TOO_BIG_FOR_BIN"), 1);
        let src = source(&root).with_mode(delete::Mode::Recycle);
        let c = scanned(&src, "android:avd:a");
        assert_eq!(src.clean(&c, false), CleanOutcome::Failed { reason: delete::TOO_BIG.into() });
        assert!(f.join("config.ini").exists(), "back in its place");
        assert!(avd_dir(&root).join("a.ini").exists(), "its .ini kept");
    }
}
