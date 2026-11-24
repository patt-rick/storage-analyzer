//! Global package-manager caches at fixed locations under `%LOCALAPPDATA%`
//! and `%USERPROFILE%`. These sit in tool areas the project walker never
//! enters; a cache is allowed there only at its exact table location,
//! recomputed from the environment at clean time, never by a looser rule.

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::Ordering;

use super::project::{norm, try_norm, SkipSet};
use super::{ScanCtx, Source};
use crate::defaults;
use crate::delete;
use crate::git::GitBadge;
use crate::model::{Candidate, CandidateKind, CleanOutcome};
use crate::platform;
use crate::proc::{ProcError, SystemTools, Tools};
use crate::running::{ProcInfo, Processes, SystemProcesses};
use crate::safety;
use crate::size::{self, Measured};
use crate::store::Settings;

/// Caches bigger than this start ticked (shown as "1.0 GB").
pub const PRETICK_BYTES: u64 = 1 << 30;
/// The group every cache row is shown under.
pub const GROUP: &str = "Global caches";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Base {
    LocalAppData,
    UserProfile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Busy {
    Never,
    Cargo,
    Gradle,
}

/// How a tool is told which folder to clean, so it can only act on the
/// folder the user confirmed.
#[derive(Clone, Copy, Debug)]
enum Pin {
    /// `<flag> <path>` appended to the arguments.
    Arg(&'static str),
    /// `<var>=<path>` in the tool's environment.
    Env(&'static str),
}

struct Tool {
    program: &'static str,
    args: &'static [&'static str],
    pin: Pin,
    /// Families of inherited variables (prefixes) removed before the tool
    /// runs: anything in them could load code or swap config (Decision 19).
    remove_prefixes: &'static [&'static str],
    extra_env: &'static [(&'static str, &'static str)],
    /// Variable naming the tool's per-user config file, pointed at a file
    /// that doesn't exist (npm, pnpm): `~\.npmrc` sits in the home folder's
    /// working tree. Yarn gets `--no-default-rc` in `args` instead.
    no_user_config: Option<&'static str>,
}

pub struct CacheSpec {
    pub key: &'static str,
    pub label: &'static str,
    base: Base,
    tail: &'static [&'static str],
    /// `None`: Sweep deletes the folder itself.
    tool: Option<Tool>,
    /// With a tool: delete the folder by hand when the tool isn't installed.
    fallback_delete: bool,
    busy: Busy,
    /// The tool keeps its own git clones inside (Cargo checkouts).
    git_inside_ok: bool,
    /// May start ticked when big.
    pre_tick: bool,
    /// Shown with a dry run's size when the clean may free much less.
    dry_run_note: Option<&'static str>,
    /// Without a tool: the tool that re-downloads what Sweep deletes, named
    /// in the row's note.
    rebuilt_by: Option<&'static str>,
}

/// Node tools (npm, pnpm, Yarn, and corepack when it is the shim): code
/// (`NODE_OPTIONS=--require ...`), config (`npm_config_*`, `YARN_*`, incl.
/// Yarn's `YARN_YARN_PATH`) and corepack's own switches.
const NODE_VARS: &[&str] = &["NODE_", "npm_config_", "PNPM_", "YARN_", "COREPACK_"];
/// Set for every Node tool after `NODE_VARS` is cleared: a corepack shim
/// never downloads a package manager mid-clean.
const NODE_SET: &[(&str, &str)] = &[("COREPACK_ENABLE_NETWORK", "0")];
/// pip and the Python it runs on (`PYTHONPATH`, `PYTHONHOME`, `PYTHONSTARTUP`...).
const PIP_VARS: &[&str] = &["PIP_", "PYTHON"];
/// The dotnet host, the runtime, the SDK and NuGet (`DOTNET_STARTUP_HOOKS`,
/// `DOTNET_ADDITIONAL_DEPS`, `COMPlus_*` = old spelling of every `DOTNET_*`
/// runtime switch, `CORECLR_PROFILER_PATH` = a native DLL loaded into the
/// process, `COREHOST_*`, `NUGET_*`, `MSBuild*`).
const DOTNET_VARS: &[&str] = &["DOTNET_", "COMPLUS_", "CORECLR_", "COREHOST_", "NUGET_", "MSBUILD"];

pub const CACHES: &[CacheSpec] = &[
    CacheSpec {
        key: "npm",
        label: "npm cache",
        base: Base::LocalAppData,
        tail: &["npm-cache"],
        tool: Some(Tool {
            program: "npm",
            args: &["cache", "clean", "--force"],
            pin: Pin::Arg("--cache"),
            remove_prefixes: NODE_VARS,
            extra_env: &[("COREPACK_ENABLE_NETWORK", "0"), ("npm_config_update_notifier", "false")],
            no_user_config: Some("npm_config_userconfig"),
        }),
        fallback_delete: true,
        busy: Busy::Never,
        git_inside_ok: false,
        pre_tick: true,
        dry_run_note: None,
        rebuilt_by: None,
    },
    CacheSpec {
        key: "pnpm",
        label: "pnpm store",
        base: Base::LocalAppData,
        tail: &["pnpm", "store"],
        tool: Some(Tool {
            program: "pnpm",
            args: &["store", "prune"],
            pin: Pin::Arg("--store-dir"),
            remove_prefixes: NODE_VARS,
            extra_env: NODE_SET,
            no_user_config: Some("npm_config_userconfig"),
        }),
        // Live projects hard-link into the store: never deleted wholesale.
        fallback_delete: false,
        busy: Busy::Never,
        git_inside_ok: false,
        pre_tick: false,
        dry_run_note: Some("A prune frees only what no project uses, which may be much less than the store's size"),
        rebuilt_by: None,
    },
    CacheSpec {
        key: "yarn",
        label: "Yarn cache",
        base: Base::LocalAppData,
        tail: &["Yarn", "Cache"],
        tool: Some(Tool {
            program: "yarn",
            // `--no-default-rc`: no `.yarnrc`/`.npmrc` from the profile root
            // (Yarn 1 runs a `yarn-path` named there).
            args: &["--no-default-rc", "cache", "clean"],
            pin: Pin::Arg("--cache-folder"),
            remove_prefixes: NODE_VARS,
            extra_env: NODE_SET,
            no_user_config: None,
        }),
        fallback_delete: true,
        busy: Busy::Never,
        git_inside_ok: false,
        pre_tick: true,
        dry_run_note: None,
        rebuilt_by: None,
    },
    CacheSpec {
        key: "cargo-registry-cache",
        label: "Cargo registry cache",
        base: Base::UserProfile,
        tail: &[".cargo", "registry", "cache"],
        tool: None,
        fallback_delete: false,
        busy: Busy::Cargo,
        git_inside_ok: false,
        pre_tick: true,
        dry_run_note: None,
        rebuilt_by: Some("Cargo"),
    },
    CacheSpec {
        key: "cargo-registry-src",
        label: "Cargo registry sources",
        base: Base::UserProfile,
        tail: &[".cargo", "registry", "src"],
        tool: None,
        fallback_delete: false,
        busy: Busy::Cargo,
        git_inside_ok: false,
        pre_tick: true,
        dry_run_note: None,
        rebuilt_by: Some("Cargo"),
    },
    CacheSpec {
        key: "cargo-git-checkouts",
        label: "Cargo git checkouts",
        base: Base::UserProfile,
        tail: &[".cargo", "git", "checkouts"],
        tool: None,
        fallback_delete: false,
        busy: Busy::Cargo,
        // Cargo's own clones; it recreates them from `git\db`.
        git_inside_ok: true,
        pre_tick: true,
        dry_run_note: None,
        rebuilt_by: Some("Cargo"),
    },
    CacheSpec {
        key: "gradle",
        label: "Gradle caches",
        base: Base::UserProfile,
        tail: &[".gradle", "caches"],
        tool: None,
        fallback_delete: false,
        busy: Busy::Gradle,
        git_inside_ok: false,
        pre_tick: true,
        dry_run_note: None,
        rebuilt_by: Some("Gradle"),
    },
    CacheSpec {
        key: "pip",
        label: "pip cache",
        base: Base::LocalAppData,
        tail: &["pip", "Cache"],
        tool: Some(Tool {
            program: "pip",
            // `--isolated`: ignore environment variables and per-user config.
            args: &["--isolated", "cache", "purge"],
            pin: Pin::Arg("--cache-dir"),
            remove_prefixes: PIP_VARS,
            extra_env: &[],
            no_user_config: None,
        }),
        fallback_delete: true,
        busy: Busy::Never,
        git_inside_ok: false,
        pre_tick: true,
        dry_run_note: None,
        rebuilt_by: None,
    },
    CacheSpec {
        key: "nuget",
        label: "NuGet packages",
        base: Base::UserProfile,
        tail: &[".nuget", "packages"],
        tool: Some(Tool {
            program: "dotnet",
            args: &["nuget", "locals", "global-packages", "--clear"],
            pin: Pin::Env("NUGET_PACKAGES"),
            remove_prefixes: DOTNET_VARS,
            extra_env: &[("DOTNET_NOLOGO", "1"), ("DOTNET_CLI_TELEMETRY_OPTOUT", "1")],
            no_user_config: None,
        }),
        fallback_delete: true,
        busy: Busy::Never,
        git_inside_ok: false,
        pre_tick: true,
        dry_run_note: None,
        rebuilt_by: None,
    },
];

/// The two folders every cache location is built from, and the folder tools
/// run in (the Windows folder, outside every scan root; Decision 19).
#[derive(Clone, Debug, Default)]
pub struct CacheEnv {
    pub local_app_data: Option<PathBuf>,
    pub user_profile: Option<PathBuf>,
    pub system_root: Option<PathBuf>,
}

fn process_var(k: &str) -> Option<OsString> {
    std::env::var_os(k)
}

impl CacheEnv {
    /// Private: outside this module the environment comes only from
    /// `from_process`, so `SystemRoot` never picks the tools' working folder.
    fn from_vars(get: impl Fn(&str) -> Option<OsString>) -> Self {
        CacheEnv {
            local_app_data: get("LOCALAPPDATA").map(PathBuf::from),
            user_profile: get("USERPROFILE").map(PathBuf::from),
            system_root: get("SystemRoot").map(PathBuf::from),
        }
    }

    /// The real environment. The tools' working folder comes from the OS
    /// (`GetSystemWindowsDirectoryW`), never from the user-settable
    /// `SystemRoot` variable: its admin-only ACL is what Decision 19 relies on.
    pub fn from_process() -> Self {
        CacheEnv { system_root: crate::platform::windows_dir(), ..Self::from_vars(process_var) }
    }
}

/// A base folder Sweep will build a cache path on, or run a tool in: a
/// plain local drive path (`C:\...`: never a network share, `\\?\` or
/// `\\.\` form), absolute, no `.`/`..`, and not a drive root.
pub(crate) fn usable_base(p: &Path) -> bool {
    let local_drive = matches!(
        p.components().next(),
        Some(Component::Prefix(pre)) if matches!(pre.kind(), Prefix::Disk(_))
    );
    local_drive
        && p.is_absolute()
        && p.parent().is_some()
        && p.components().all(|c| !matches!(c, Component::CurDir | Component::ParentDir))
}

/// Where `spec` lives under `env`; `None` when its base is unset or unusable.
pub fn location(spec: &CacheSpec, env: &CacheEnv) -> Option<PathBuf> {
    let base = match spec.base {
        Base::LocalAppData => env.local_app_data.as_ref(),
        Base::UserProfile => env.user_profile.as_ref(),
    }?;
    if !usable_base(base) {
        return None;
    }
    Some(spec.tail.iter().fold(base.clone(), |p, t| p.join(t)))
}

pub fn id_of(spec: &CacheSpec) -> String {
    format!("cache:{}", spec.key)
}

pub fn spec_for_id(id: &str) -> Option<&'static CacheSpec> {
    let key = id.strip_prefix("cache:")?;
    CACHES.iter().find(|s| s.key == key)
}

fn is_cargo(name: &str) -> bool {
    ["cargo.exe", "rustc.exe", "rust-analyzer.exe", "rustdoc.exe", "clippy-driver.exe"].contains(&name)
        || name.starts_with("cargo-")
}

fn is_java(name: &str) -> bool {
    name == "java.exe" || name == "javaw.exe"
}

/// A Java command line that is a Gradle daemon or the Kotlin compile daemon
/// Gradle starts (it reads the Gradle caches too).
fn is_gradle_daemon(cmd: &str) -> bool {
    cmd.contains("org.gradle.") || cmd.contains("org.jetbrains.kotlin.daemon")
}

/// Why `busy` rules out touching the cache now. Fails closed: an unreadable
/// process list, or a Java process whose command line can't be read, counts
/// as busy.
fn busy_reason(busy: Busy, procs: &Result<Vec<ProcInfo>, String>) -> Option<&'static str> {
    if busy == Busy::Never {
        return None;
    }
    let Ok(list) = procs else {
        return Some("Can't check which programs are running");
    };
    match busy {
        Busy::Never => None,
        Busy::Cargo => list.iter().any(|p| is_cargo(&p.name)).then_some("Cargo or rustc is running"),
        Busy::Gradle => list
            .iter()
            .any(|p| is_java(&p.name) && p.cmd.as_deref().is_none_or(is_gradle_daemon))
            .then_some("A Gradle daemon is running"),
    }
}

/// Pre-tick rule for a cache row (eligibility already checked by the caller).
pub fn tick_decision(c: &Candidate) -> Result<(), String> {
    let Some(spec) = spec_for_id(&c.id) else {
        return Err("Not a known cache".into());
    };
    if !spec.pre_tick {
        return Err("Pruning frees only what no project uses; the size is the whole store".into());
    }
    match c.size {
        None => Err("Not measured yet".into()),
        Some(s) if s <= PRETICK_BYTES => Err("Under 1 GB".into()),
        Some(_) => Ok(()),
    }
}

/// Does a resolved (`try_norm`) path lie on another machine? `try_norm`
/// turns `\\?\UNC\host\share` into `\\host\share`, so any leading `\\` (or
/// `//`) counts: a mapped network drive resolves to one.
fn on_network(normalized: &Path) -> bool {
    let s = normalized.to_string_lossy();
    s.starts_with(r"\\") || s.starts_with("//")
}

/// What a fresh measurement rules out.
fn refusal(spec: &CacheSpec, m: &Measured) -> Option<&'static str> {
    if m.unreadable > 0 {
        Some("Part of it can't be read")
    } else if m.has_git && !spec.git_inside_ok {
        Some("Contains a git repository")
    } else if m.links > 0 && spec.tool.is_some() {
        // A tool may follow a junction and delete what it points to.
        Some("Contains a link; Sweep won't let a tool clean it")
    } else {
        None
    }
}

/// The global caches of npm, pnpm, Yarn, Cargo, Gradle, pip and NuGet.
pub struct CacheSource {
    env: CacheEnv,
    /// The user's exclusions only: caches sit in tool areas by design.
    user: SkipSet,
    tools: Box<dyn Tools>,
    procs: Box<dyn Processes>,
}

impl CacheSource {
    pub fn new(env: CacheEnv, user: SkipSet, tools: Box<dyn Tools>, procs: Box<dyn Processes>) -> Self {
        CacheSource { env, user, tools, procs }
    }

    pub fn standard(settings: &Settings) -> Self {
        CacheSource::new(
            CacheEnv::from_process(),
            SkipSet::user_only(&settings.path_exclusions, &settings.name_exclusions),
            Box::new(SystemTools),
            Box::new(SystemProcesses),
        )
    }

    /// Every check that needs no measurement. `path` is `spec`'s location.
    fn assess(&self, spec: &CacheSpec, path: &Path, procs: &Result<Vec<ProcInfo>, String>) -> Result<(), String> {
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
        // A drive letter mapped to a share (a redirected profile) passes
        // `usable_base`; its resolved form is `\\host\share\...`.
        if on_network(&normalized) {
            return Err("On a network drive".into());
        }
        if self.user.skips_path(&normalized) || self.user.skips_any_name(&normalized) {
            return Err("Excluded by you".into());
        }
        if let Some(r) = busy_reason(spec.busy, procs) {
            return Err(r.into());
        }
        if let Some(t) = &spec.tool {
            if !spec.fallback_delete && self.tools.find(t.program).is_none() {
                return Err(format!("{} is not installed; Sweep never deletes it by hand", t.program));
            }
        }
        Ok(())
    }

    /// How the row will be cleaned, shown on it.
    fn note(&self, spec: &CacheSpec) -> Option<String> {
        let Some(t) = spec.tool.as_ref() else {
            return spec.rebuilt_by.map(|who| format!("Sweep deletes this folder; {who} re-downloads what it needs"));
        };
        Some(match self.tools.find(t.program) {
            Some(_) => format!("Cleaned with {} {}", t.program, t.args.join(" ")),
            None if spec.fallback_delete => format!("{} not found: Sweep deletes the folder", t.program),
            None => format!("{} not found", t.program),
        })
    }

    fn build(&self, spec: &CacheSpec, path: &Path, procs: &Result<Vec<ProcInfo>, String>, ctx: &ScanCtx) -> Candidate {
        let a = self.assess(spec, path, procs);
        // Only an eligible row gets a canonical folder. A refused one may be
        // a link (`canonicalize` would name its target) and must never hide a
        // real row through the by-folder de-duplication or `drop_nested`; an
        // empty canonical also makes its clean refuse (`still_same_folder`).
        let canonical = match &a {
            Ok(()) => fs::canonicalize(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            Err(_) => String::new(),
        };
        let mut c = Candidate {
            id: id_of(spec),
            kind: CandidateKind::Cache,
            path: path.to_string_lossy().into_owned(),
            folder: spec.label.to_string(),
            project: GROUP.to_string(),
            size: None,
            badge: GitBadge::NotApplicable,
            last_touched: None,
            eligible: a.is_ok(),
            reason: a.err(),
            note: self.note(spec),
            pre_ticked: false,
            tick_reason: None,
            canonical,
        };
        defaults::apply_tick(&mut c, ctx.now, ctx.age_days);
        c
    }
}

impl Source for CacheSource {
    fn kind(&self) -> CandidateKind {
        CandidateKind::Cache
    }

    fn detect(&self, ctx: &ScanCtx, found: &(dyn Fn(Candidate) + Sync)) {
        if ctx.cancel.load(Ordering::Relaxed) {
            return;
        }
        let procs = self.procs.snapshot();
        for spec in CACHES {
            let Some(path) = location(spec, &self.env) else { continue };
            // Missing: not a candidate. Anything else odd is shown, refused.
            if fs::symlink_metadata(&path).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
                continue;
            }
            found(self.build(spec, &path, &procs, ctx));
        }
    }

    fn after_measure(&self, c: &mut Candidate, m: &Measured, now: i64, age_days: u32) -> Option<&'static str> {
        let refused = match spec_for_id(&c.id) {
            Some(spec) => refusal(spec, m),
            None => Some("Not a known cache"),
        };
        // The size is known now, so the "> 1 GiB" rule can decide.
        if refused.is_none() {
            defaults::apply_tick(c, now, age_days);
        }
        refused
    }

    fn excluded_now(&self, c: &Candidate) -> bool {
        let p = norm(Path::new(&c.path));
        self.user.skips_path(&p) || self.user.skips_any_name(&p)
    }

    fn clean(&self, c: &Candidate, dry_run: bool) -> CleanOutcome {
        self.clean_cache(c, dry_run)
    }
}

impl CacheSource {
    fn clean_cache(&self, c: &Candidate, dry_run: bool) -> CleanOutcome {
        let skipped = |r: &str| CleanOutcome::Skipped { reason: r.to_string() };
        if !c.eligible {
            return skipped("Not eligible");
        }
        let Some(spec) = spec_for_id(&c.id) else {
            return skipped("Not a known cache");
        };
        // Still exactly where this cache lives, judged from the environment now.
        let Some(expected) = location(spec, &self.env) else {
            return skipped("Cache location is no longer set");
        };
        // ASCII case only: Unicode folding (`to_lowercase`) would match names
        // NTFS keeps apart (the Kelvin sign and `k`).
        if !Path::new(&c.path).as_os_str().eq_ignore_ascii_case(expected.as_os_str()) {
            return skipped("Cache location changed since the scan");
        }
        let path = expected.as_path();
        if let Err(r) = safety::still_same_folder(path, &c.canonical) {
            return skipped(r);
        }
        if let Err(reason) = self.assess(spec, path, &self.procs.snapshot()) {
            return CleanOutcome::Skipped { reason };
        }
        let Some(m) = size::measure_alone(path) else {
            return skipped("Can't be read right now");
        };
        if let Some(r) = refusal(spec, &m) {
            return skipped(r);
        }
        // The checks above take a while: re-check for a swapped-in link right
        // before acting.
        if let Err(r) = safety::still_same_folder(path, &c.canonical) {
            return skipped(r);
        }
        if dry_run {
            return CleanOutcome::DryRun { bytes: m.bytes, note: spec.dry_run_note.map(String::from) };
        }
        match &spec.tool {
            None => delete::delete_moved_aside(path, m.bytes),
            Some(t) => self.run_tool(spec, t, path, &c.canonical, m.bytes),
        }
    }

    /// Run the cache's own tool, pinned to `path`. Only a tool that isn't
    /// installed leads to deleting by hand, and only where the table allows.
    fn run_tool(&self, spec: &CacheSpec, t: &Tool, path: &Path, canonical: &str, before: u64) -> CleanOutcome {
        let not_installed = || {
            if spec.fallback_delete {
                // The tool lookup (and a failed start) took time: re-check
                // for a swapped-in link right before deleting by hand.
                if let Err(r) = safety::still_same_folder(path, canonical) {
                    return CleanOutcome::Skipped { reason: r.into() };
                }
                delete::delete_moved_aside(path, before)
            } else {
                CleanOutcome::Skipped {
                    reason: format!("{} is not installed; Sweep never deletes it by hand", t.program),
                }
            }
        };
        let Some(program) = self.tools.find(t.program) else {
            return not_installed();
        };
        // Never a folder under the profile or a scan root: npm, pnpm, Yarn and
        // dotnet look for project files and config (`package.json`, `.npmrc`,
        // `.yarnrc`, `global.json`, `NuGet.Config`) in the working folder and
        // every folder above it. The Windows folder (from the OS) and its
        // drive root are admin-owned; it must resolve to a local folder.
        let Some(cwd) = self
            .env
            .system_root
            .as_deref()
            .filter(|p| usable_base(p) && try_norm(p).is_ok_and(|n| !on_network(&n)))
        else {
            return CleanOutcome::Skipped { reason: format!("Can't find a safe folder to run {} in", t.program) };
        };
        let Some(path_str) = path.to_str() else {
            return CleanOutcome::Skipped { reason: "Path can't be passed to the tool".into() };
        };
        // Per-user rc files at the profile root (`~\.npmrc`) sit in the home
        // folder's working tree (a git repo on the owner's machine): npm and
        // pnpm are pointed at a user config that doesn't exist, in the
        // admin-owned working folder, so no such file can appear there.
        let no_rc = cwd.join("sweep-no-user-config");
        let Some(no_rc_str) = no_rc.to_str() else {
            return CleanOutcome::Skipped { reason: format!("Can't find a safe folder to run {} in", t.program) };
        };
        if t.no_user_config.is_some() && fs::symlink_metadata(&no_rc).is_ok() {
            return CleanOutcome::Skipped { reason: format!("{} exists; Sweep won't run {}", no_rc.display(), t.program) };
        }
        let mut args: Vec<String> = t.args.iter().map(|a| a.to_string()).collect();
        // A `.cmd` shim finds `node` by name: never in the working folder.
        let mut env: Vec<(&str, &str)> = vec![("NoDefaultCurrentDirectoryInExePath", "1")];
        env.extend_from_slice(t.extra_env);
        if let Some(var) = t.no_user_config {
            env.push((var, no_rc_str));
        }
        match t.pin {
            Pin::Arg(flag) => {
                args.push(flag.to_string());
                args.push(path_str.to_string());
            }
            Pin::Env(var) => env.push((var, path_str)),
        }
        // The tool's variable families are cleared first, then `env` is set
        // (so the `NUGET_PACKAGES` pin survives clearing `NUGET_*`). If a
        // family member can't be cleared, the tool doesn't run: Failed.
        let outcome = match self.tools.run(&program, &args, cwd, &env, t.remove_prefixes) {
            Ok(o) if o.code == Some(0) => CleanOutcome::Freed { bytes: before.saturating_sub(remaining(path)) },
            Ok(o) => after_failure(
                path,
                before,
                format!("{} failed ({}): {}", t.program, exit_text(o.code), last_line(&o.stderr)),
            ),
            // Only a program that is really gone counts as not installed; a
            // spawn that says "not found" for any other reason is a failure.
            Err(ProcError::NotFound)
                if fs::symlink_metadata(&program).is_err_and(|e| e.kind() == ErrorKind::NotFound) =>
            {
                return not_installed();
            }
            Err(e) => after_failure(path, before, format!("{} {e}", t.program)),
        };
        // The tool resolved the path by name for its whole run (Decision 22's
        // accepted window): say so if the folder was swapped meanwhile. A
        // folder the tool removed itself is fine, unless a link now sits
        // above it (the path may be missing only because of the link).
        let check = match safety::still_same_folder(path, canonical) {
            Err("No longer exists") => path.parent().map_or(Ok(()), safety::no_links_on_path),
            other => other,
        };
        match check {
            Err(r) => CleanOutcome::Failed {
                reason: format!("{r} while {} ran; check {}", t.program, path.display()),
            },
            Ok(()) => outcome,
        }
    }
}

/// A tool failed or timed out: Partial if some of the cache went, else Failed.
fn after_failure(path: &Path, before: u64, reason: String) -> CleanOutcome {
    let left = remaining(path);
    if left < before {
        CleanOutcome::Partial { freed: before - left, reason }
    } else {
        CleanOutcome::Failed { reason }
    }
}

/// Bytes left at `path` after a tool ran: 0 if the folder is gone; if it
/// can't be measured, `u64::MAX`, so nothing is claimed as freed.
fn remaining(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => 0,
        _ => size::measure_alone(path).map_or(u64::MAX, |m| m.bytes),
    }
}

fn exit_text(code: Option<i32>) -> String {
    code.map_or_else(|| "no exit code".to_string(), |c| format!("exit code {c}"))
}

/// The last non-empty line of a tool's error output, at most 200 characters.
fn last_line(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no message");
    line.chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::defaults;
    use crate::git::GitBadge;
    use crate::model::{Candidate, CandidateKind};

    fn env(local: &str, profile: &str) -> CacheEnv {
        CacheEnv {
            local_app_data: Some(PathBuf::from(local)),
            user_profile: Some(PathBuf::from(profile)),
            system_root: Some(PathBuf::from(r"C:\Windows")),
        }
    }

    #[test]
    fn every_location_comes_from_the_environment() {
        let e = env(r"C:\L", r"C:\U");
        let got: Vec<(&str, PathBuf)> = CACHES.iter().map(|s| (s.key, location(s, &e).unwrap())).collect();
        let want: Vec<(&str, PathBuf)> = [
            ("npm", r"C:\L\npm-cache"),
            ("pnpm", r"C:\L\pnpm\store"),
            ("yarn", r"C:\L\Yarn\Cache"),
            ("cargo-registry-cache", r"C:\U\.cargo\registry\cache"),
            ("cargo-registry-src", r"C:\U\.cargo\registry\src"),
            ("cargo-git-checkouts", r"C:\U\.cargo\git\checkouts"),
            ("gradle", r"C:\U\.gradle\caches"),
            ("pip", r"C:\L\pip\Cache"),
            ("nuget", r"C:\U\.nuget\packages"),
        ]
        .into_iter()
        .map(|(k, p)| (k, PathBuf::from(p)))
        .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn unset_relative_root_or_dotted_bases_give_no_location() {
        let npm = &CACHES[0];
        assert_eq!(npm.key, "npm");
        assert_eq!(location(npm, &CacheEnv::default()), None);
        // (`C:\a\.\b` needs no case: `components()` drops the `.`, and it names `C:\a\b` anyway.)
        // Relative, drive-relative, a drive root, `..`, and anything that
        // isn't a plain local drive path (network shares, `\\?\`, `\\.\`).
        for bad in [
            r"rel\x",
            r"\L",
            r"C:\",
            "C:",
            r"C:\a\..\b",
            r"\\srv\share\L",
            r"\\?\C:\L",
            r"\\?\UNC\srv\share\L",
            r"\\.\C:\L",
        ] {
            assert_eq!(location(npm, &env(bad, r"C:\U")), None, "{bad}");
        }
        assert!(usable_base(Path::new(r"C:\Windows")));
        assert!(!usable_base(Path::new(r"\\srv\share\Windows")));
    }

    #[test]
    fn env_is_read_from_localappdata_and_userprofile() {
        let e = CacheEnv::from_vars(|k| match k {
            "LOCALAPPDATA" => Some(r"C:\L".into()),
            "USERPROFILE" => Some(r"C:\U".into()),
            "SystemRoot" => Some(r"C:\Windows".into()),
            _ => None,
        });
        assert_eq!(e.local_app_data, Some(PathBuf::from(r"C:\L")));
        assert_eq!(e.user_profile, Some(PathBuf::from(r"C:\U")));
        assert_eq!(e.system_root, Some(PathBuf::from(r"C:\Windows")));
    }

    #[test]
    fn ids_map_back_to_their_cache() {
        for s in CACHES {
            assert_eq!(spec_for_id(&id_of(s)).map(|x| x.key), Some(s.key));
        }
        assert!(spec_for_id("cache:nope").is_none());
        assert!(spec_for_id(r"C:\p\node_modules").is_none());
    }

    fn p(name: &str, cmd: Option<&str>) -> ProcInfo {
        ProcInfo { name: name.into(), cmd: cmd.map(String::from) }
    }

    #[test]
    fn cargo_and_gradle_wait_for_their_tools() {
        let ok = |v: Vec<ProcInfo>| -> Result<Vec<ProcInfo>, String> { Ok(v) };
        let none = ok(vec![p("explorer.exe", Some("explorer"))]);
        assert_eq!(busy_reason(Busy::Cargo, &none), None);
        assert_eq!(busy_reason(Busy::Gradle, &none), None);
        for cargo in ["cargo.exe", "rustc.exe", "cargo-watch.exe", "rust-analyzer.exe", "rustdoc.exe", "clippy-driver.exe"] {
            assert_eq!(busy_reason(Busy::Cargo, &ok(vec![p(cargo, None)])), Some("Cargo or rustc is running"));
        }
        assert_eq!(busy_reason(Busy::Gradle, &ok(vec![p("cargo.exe", None)])), None);
        let daemon = ok(vec![p("java.exe", Some("java -cp x org.gradle.launcher.daemon.bootstrap.GradleDaemon 8.10"))]);
        assert_eq!(busy_reason(Busy::Gradle, &daemon), Some("A Gradle daemon is running"));
        assert_eq!(busy_reason(Busy::Gradle, &ok(vec![p("java.exe", None)])), Some("A Gradle daemon is running"), "unreadable java counts");
        assert_eq!(busy_reason(Busy::Gradle, &ok(vec![p("javaw.exe", Some("javaw -jar app.jar"))])), None);
        for java in ["java.exe", "javaw.exe"] {
            let kotlin = ok(vec![p(java, Some("java -cp k.jar org.jetbrains.kotlin.daemon.KotlinCompileDaemon"))]);
            assert_eq!(busy_reason(Busy::Gradle, &kotlin), Some("A Gradle daemon is running"), "{java}");
        }
        let kotlin_cmd = ok(vec![p("kotlinc.exe", Some("kotlinc org.jetbrains.kotlin.daemon"))]);
        assert_eq!(busy_reason(Busy::Gradle, &kotlin_cmd), None, "only a Java process counts");
        let unknown: Result<Vec<ProcInfo>, String> = Err("no".into());
        assert_eq!(busy_reason(Busy::Cargo, &unknown), Some("Can't check which programs are running"));
        assert_eq!(busy_reason(Busy::Gradle, &unknown), Some("Can't check which programs are running"));
        assert_eq!(busy_reason(Busy::Never, &unknown), None);
    }

    fn measured(key: &str, size: Option<u64>) -> Candidate {
        Candidate {
            id: format!("cache:{key}"),
            kind: CandidateKind::Cache,
            path: String::new(),
            folder: key.into(),
            project: GROUP.into(),
            size,
            badge: GitBadge::NotApplicable,
            last_touched: None,
            eligible: true,
            reason: None,
            note: None,
            pre_ticked: false,
            tick_reason: None,
            canonical: String::new(),
        }
    }

    #[test]
    fn big_caches_start_ticked_except_the_pnpm_store() {
        let t = |c: &Candidate| defaults::tick_decision(c, 0, 30);
        assert_eq!(t(&measured("npm", Some(PRETICK_BYTES + 1))), Ok(()));
        assert_eq!(t(&measured("gradle", Some(PRETICK_BYTES * 20))), Ok(()));
        assert_eq!(t(&measured("npm", Some(PRETICK_BYTES))), Err("Under 1 GB".into()));
        assert_eq!(t(&measured("npm", None)), Err("Not measured yet".into()));
        assert!(t(&measured("pnpm", Some(PRETICK_BYTES * 10))).unwrap_err().contains("whole store"));
        assert!(t(&measured("nope", Some(PRETICK_BYTES * 10))).is_err());
        let mut off = measured("npm", Some(PRETICK_BYTES * 10));
        off.eligible = false;
        off.reason = Some("Cargo or rustc is running".into());
        assert_eq!(t(&off), Err("Cargo or rustc is running".into()));
    }

    use crate::proc::{Output, ProcError, Tools};
    use crate::running::Processes;
    use crate::sources::project::{SkipSet, WalkStats};
    use crate::sources::{ScanCtx, Source};
    use crate::testutil::{junction, tmp, write, Deny};
    use std::fs;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Debug)]
    struct Call {
        program: PathBuf,
        args: Vec<String>,
        cwd: PathBuf,
        env: Vec<(String, String)>,
        remove_prefixes: Vec<String>,
    }

    type RunFn = dyn Fn(&[String]) -> Result<Output, ProcError> + Send + Sync;

    struct FakeTools {
        installed: Vec<&'static str>,
        run: Box<RunFn>,
        calls: Arc<Mutex<Vec<Call>>>,
    }

    impl Tools for FakeTools {
        fn find(&self, name: &str) -> Option<PathBuf> {
            self.installed.contains(&name).then(|| PathBuf::from(format!(r"C:\fake\{name}.cmd")))
        }
        fn run(&self, program: &Path, args: &[String], cwd: &Path, env: &[(&str, &str)], remove_prefixes: &[&str]) -> Result<Output, ProcError> {
            self.calls.lock().unwrap().push(Call {
                program: program.to_path_buf(),
                args: args.to_vec(),
                cwd: cwd.to_path_buf(),
                env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                remove_prefixes: remove_prefixes.iter().map(|s| s.to_string()).collect(),
            });
            (self.run)(args)
        }
    }

    fn exit(code: i32, stderr: &str) -> Output {
        Output { code: Some(code), stdout: vec![], stderr: stderr.as_bytes().to_vec() }
    }

    /// Tools that are installed and succeed without touching anything.
    fn tools(installed: &[&'static str]) -> (FakeTools, Arc<Mutex<Vec<Call>>>) {
        tools_running(installed, |_| Ok(exit(0, "")))
    }

    fn tools_running(
        installed: &[&'static str],
        run: impl Fn(&[String]) -> Result<Output, ProcError> + Send + Sync + 'static,
    ) -> (FakeTools, Arc<Mutex<Vec<Call>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (FakeTools { installed: installed.to_vec(), run: Box::new(run), calls: calls.clone() }, calls)
    }

    const ALL_TOOLS: &[&str] = &["npm", "pnpm", "yarn", "pip", "dotnet"];

    struct FakeProcs(Result<Vec<ProcInfo>, String>);
    impl Processes for FakeProcs {
        fn snapshot(&self) -> Result<Vec<ProcInfo>, String> {
            self.0.clone()
        }
    }

    fn quiet() -> Result<Vec<ProcInfo>, String> {
        Ok(vec![p("explorer.exe", Some("explorer"))])
    }

    /// Caches under `root`; tools run in `root\sys`, which exists (the
    /// working folder must resolve to a local folder).
    fn temp_env(root: &Path) -> CacheEnv {
        fs::create_dir_all(root.join("sys")).unwrap();
        CacheEnv {
            local_app_data: Some(root.join("Local")),
            user_profile: Some(root.join("me")),
            system_root: Some(root.join("sys")),
        }
    }

    fn source_with(env: &CacheEnv, user: SkipSet, tools: FakeTools, procs: Result<Vec<ProcInfo>, String>) -> CacheSource {
        CacheSource::new(env.clone(), user, Box::new(tools), Box::new(FakeProcs(procs)))
    }

    fn source(env: &CacheEnv, tools: FakeTools, procs: Result<Vec<ProcInfo>, String>) -> CacheSource {
        source_with(env, SkipSet::user_only(&[], &[]), tools, procs)
    }

    fn detect(src: &CacheSource) -> Vec<Candidate> {
        let (stats, cancel) = (WalkStats::default(), AtomicBool::new(false));
        let ctx = ScanCtx { now: 0, age_days: 30, cancel: &cancel, stats: &stats };
        let out = Mutex::new(Vec::new());
        src.detect(&ctx, &|c| out.lock().unwrap().push(c));
        let mut v = out.into_inner().unwrap();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }

    fn row<'a>(v: &'a [Candidate], key: &str) -> &'a Candidate {
        v.iter().find(|c| c.id == format!("cache:{key}")).unwrap_or_else(|| panic!("no {key} row"))
    }

    #[test]
    fn reports_existing_caches_only_with_stable_ids() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/_cacache/a"), 10);
        write(&root.join("me/.cargo/registry/cache/b"), 10);
        let v = detect(&source(&e, tools(ALL_TOOLS).0, quiet()));
        let ids: Vec<&str> = v.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["cache:cargo-registry-cache", "cache:npm"]);
        let npm = row(&v, "npm");
        assert_eq!(npm.kind, CandidateKind::Cache);
        assert_eq!(npm.path, root.join("Local").join("npm-cache").to_string_lossy());
        assert_eq!((npm.folder.as_str(), npm.project.as_str()), ("npm cache", GROUP));
        assert_eq!(npm.badge, GitBadge::NotApplicable);
        assert!(npm.eligible, "{:?}", npm.reason);
        assert_eq!(npm.note.as_deref(), Some("Cleaned with npm cache clean --force"));
        assert!(!npm.canonical.is_empty());
        assert!(!npm.pre_ticked);
        assert_eq!(npm.tick_reason.as_deref(), Some("Not measured yet"));
        assert_eq!(
            row(&v, "cargo-registry-cache").note.as_deref(),
            Some("Sweep deletes this folder; Cargo re-downloads what it needs")
        );
    }

    #[test]
    fn caches_sweep_deletes_itself_say_so() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        for d in ["registry/cache", "registry/src", "git/checkouts"] {
            write(&root.join("me/.cargo").join(d).join("a"), 10);
        }
        write(&root.join("me/.gradle/caches/a"), 10);
        let v = detect(&source(&e, tools(ALL_TOOLS).0, quiet()));
        for k in ["cargo-registry-cache", "cargo-registry-src", "cargo-git-checkouts"] {
            assert_eq!(row(&v, k).note.as_deref(), Some("Sweep deletes this folder; Cargo re-downloads what it needs"), "{k}");
        }
        assert_eq!(row(&v, "gradle").note.as_deref(), Some("Sweep deletes this folder; Gradle re-downloads what it needs"));
    }

    #[test]
    fn missing_tools_fall_back_or_refuse() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a"), 10);
        write(&root.join("Local/pnpm/store/v3/a"), 10);
        let v = detect(&source(&e, tools(&[]).0, quiet()));
        let npm = row(&v, "npm");
        assert!(npm.eligible);
        assert_eq!(npm.note.as_deref(), Some("npm not found: Sweep deletes the folder"));
        let pnpm = row(&v, "pnpm");
        assert!(!pnpm.eligible);
        assert_eq!(pnpm.reason.as_deref(), Some("pnpm is not installed; Sweep never deletes it by hand"));
    }

    #[test]
    fn links_and_odd_entries_are_refused_not_hidden() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("elsewhere/keep.txt"), 10);
        fs::create_dir_all(root.join("Local")).unwrap();
        junction(&root.join("Local").join("npm-cache"), &root.join("elsewhere"));
        write(&root.join("Local/Yarn/Cache"), 10); // a file, not a folder
        let v = detect(&source(&e, tools(ALL_TOOLS).0, quiet()));
        assert_eq!(row(&v, "npm").reason.as_deref(), Some("Is a link or cloud folder"));
        assert_eq!(row(&v, "yarn").reason.as_deref(), Some("Not a folder"));
        // A refused link row never carries its target as its folder: it
        // can't hide a real row elsewhere (Decision 26).
        assert_eq!(row(&v, "npm").canonical, "");
    }

    #[test]
    fn resolved_network_paths_are_recognised() {
        assert!(on_network(Path::new(r"\\host\share\AppData\Local\npm-cache")));
        assert!(on_network(Path::new("//host/share/x")));
        assert!(!on_network(Path::new(r"C:\Users\me\AppData\Local\npm-cache")));
    }

    #[test]
    fn a_base_folder_behind_a_link_is_refused() {
        let (_t, root) = tmp();
        write(&root.join("realme/.gradle/caches/a"), 10);
        junction(&root.join("linkme"), &root.join("realme"));
        let e = CacheEnv { user_profile: Some(root.join("linkme")), ..CacheEnv::default() };
        let v = detect(&source(&e, tools(ALL_TOOLS).0, quiet()));
        assert_eq!(row(&v, "gradle").reason.as_deref(), Some("Inside a link or cloud folder"));
    }

    #[test]
    fn user_exclusions_refuse_but_tool_areas_do_not() {
        let (_t, root) = tmp();
        // The base sits in an `AppData` folder, a protected area for projects.
        let e = CacheEnv { local_app_data: Some(root.join("me").join("AppData").join("Local")), ..CacheEnv::default() };
        for c in ["npm-cache", "Yarn/Cache", "pip/Cache"] {
            write(&e.local_app_data.as_ref().unwrap().join(c).join("a"), 10);
        }
        let npm_path = e.local_app_data.as_ref().unwrap().join("npm-cache");
        let user = SkipSet::user_only(&[npm_path.display().to_string()], &["yarn".into()]);
        let v = detect(&source_with(&e, user, tools(ALL_TOOLS).0, quiet()));
        assert_eq!(row(&v, "npm").reason.as_deref(), Some("Excluded by you"));
        assert_eq!(row(&v, "yarn").reason.as_deref(), Some("Excluded by you"));
        assert!(row(&v, "pip").eligible, "{:?}", row(&v, "pip").reason);
    }

    #[test]
    fn busy_tools_refuse_their_rows_only() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("me/.cargo/registry/cache/a"), 10);
        write(&root.join("me/.gradle/caches/a"), 10);
        write(&root.join("Local/npm-cache/a"), 10);
        let v = detect(&source(&e, tools(ALL_TOOLS).0, Ok(vec![p("cargo.exe", None)])));
        assert_eq!(row(&v, "cargo-registry-cache").reason.as_deref(), Some("Cargo or rustc is running"));
        assert!(row(&v, "gradle").eligible);
        let v = detect(&source(&e, tools(ALL_TOOLS).0, Err("no".into())));
        assert_eq!(row(&v, "gradle").reason.as_deref(), Some("Can't check which programs are running"));
        assert!(row(&v, "npm").eligible, "only Cargo and Gradle rows depend on the process list");
    }

    #[test]
    fn cancelled_scan_detects_nothing() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a"), 10);
        let src = source(&e, tools(ALL_TOOLS).0, quiet());
        let (stats, cancel) = (WalkStats::default(), AtomicBool::new(true));
        let ctx = ScanCtx { now: 0, age_days: 30, cancel: &cancel, stats: &stats };
        let n = Mutex::new(0);
        src.detect(&ctx, &|_| *n.lock().unwrap() += 1);
        assert_eq!(n.into_inner().unwrap(), 0);
    }

    #[test]
    fn a_repo_or_unreadable_folder_inside_refuses_except_cargo_checkouts() {
        let m = |has_git, unreadable, links| Measured { bytes: 1, pnpm: false, has_git, unreadable, links };
        let spec = |k| spec_for_id(&format!("cache:{k}")).unwrap();
        assert_eq!(refusal(spec("npm"), &m(true, 0, 0)), Some("Contains a git repository"));
        assert_eq!(refusal(spec("cargo-git-checkouts"), &m(true, 0, 0)), None);
        assert_eq!(refusal(spec("cargo-git-checkouts"), &m(false, 1, 0)), Some("Part of it can't be read"));
        assert_eq!(refusal(spec("gradle"), &m(false, 0, 0)), None);
        assert_eq!(refusal(spec("pip"), &m(false, 0, 1)), Some("Contains a link; Sweep won't let a tool clean it"));
        assert_eq!(refusal(spec("nuget"), &m(false, 0, 1)), Some("Contains a link; Sweep won't let a tool clean it"));
        assert_eq!(refusal(spec("gradle"), &m(false, 0, 3)), None, "Sweep's own delete removes links as links");
    }

    #[test]
    fn excluded_now_follows_current_user_exclusions_only() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a"), 10);
        let c = row(&detect(&source(&e, tools(ALL_TOOLS).0, quiet())), "npm").clone();
        assert!(!source(&e, tools(ALL_TOOLS).0, quiet()).excluded_now(&c));
        let user = SkipSet::user_only(&[root.join("Local").display().to_string()], &[]);
        assert!(source_with(&e, user, tools(ALL_TOOLS).0, quiet()).excluded_now(&c));
    }

    #[test]
    fn a_big_cache_is_ticked_once_measured_and_a_refused_one_is_not() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a"), 10);
        let src = source(&e, tools(ALL_TOOLS).0, quiet());
        let mut c = row(&detect(&src), "npm").clone();
        assert!(!c.pre_ticked, "size unknown at detect");
        let big = PRETICK_BYTES * 2;
        c.size = Some(big);
        let m = |has_git| Measured { bytes: big, pnpm: false, has_git, unreadable: 0, links: 0 };
        let mut ok = c.clone();
        assert_eq!(src.after_measure(&mut ok, &m(false), 0, 30), None);
        assert!(ok.pre_ticked);
        assert_eq!(ok.tick_reason, None);
        let mut bad = c.clone();
        assert_eq!(src.after_measure(&mut bad, &m(true), 0, 30), Some("Contains a git repository"));
        assert!(!bad.pre_ticked, "a refusal is never re-ticked here; the caller refuses it");
    }

    /// Scan with every tool installed and nothing running; return the row.
    fn scanned(e: &CacheEnv, key: &str) -> Candidate {
        row(&detect(&source(e, tools(ALL_TOOLS).0, quiet())), key).clone()
    }

    #[test]
    fn tool_is_pinned_to_the_shown_folder_and_freed_is_remeasured() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        let cache = root.join("Local/npm-cache");
        write(&cache.join("_cacache/a.bin"), 100_000);
        write(&cache.join("_logs/l.txt"), 10);
        let c = scanned(&e, "npm");
        let (t, calls) = tools_running(&["npm"], |args| {
            fs::remove_dir_all(Path::new(args.last().unwrap()).join("_cacache")).unwrap();
            Ok(exit(0, ""))
        });
        let out = source(&e, t, quiet()).clean(&c, false);
        assert!(matches!(out, CleanOutcome::Freed { bytes } if bytes >= 100_000), "{out:?}");
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].program, PathBuf::from(r"C:\fake\npm.cmd"));
        assert_eq!(calls[0].args, vec!["cache", "clean", "--force", "--cache", c.path.as_str()]);
        assert_eq!(calls[0].cwd, root.join("sys"), "runs from the Windows folder, never under the profile");
        assert!(calls[0].env.contains(&("npm_config_update_notifier".into(), "false".into())));
        assert!(calls[0].env.contains(&("NoDefaultCurrentDirectoryInExePath".into(), "1".into())));
        assert!(calls[0].env.contains(&("COREPACK_ENABLE_NETWORK".into(), "0".into())));
        let no_rc = root.join("sys").join("sweep-no-user-config").to_string_lossy().into_owned();
        assert!(calls[0].env.contains(&("npm_config_userconfig".into(), no_rc)), "no ~\\.npmrc");
        assert_eq!(calls[0].remove_prefixes, vec!["NODE_", "npm_config_", "PNPM_", "YARN_", "COREPACK_"]);
        assert!(cache.join("_logs/l.txt").exists(), "only what npm removed is gone");
    }

    #[test]
    fn nuget_is_pinned_by_environment_and_pip_env_is_cleaned() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("me/.nuget/packages/x/a"), 10);
        write(&root.join("Local/pip/Cache/a"), 10);
        let (t, calls) = tools(ALL_TOOLS);
        let src = source(&e, t, quiet());
        let nuget = scanned(&e, "nuget");
        src.clean(&nuget, false);
        src.clean(&scanned(&e, "pip"), false);
        let calls = calls.lock().unwrap();
        assert_eq!(calls[0].args, vec!["nuget", "locals", "global-packages", "--clear"]);
        assert!(calls[0].env.contains(&("NUGET_PACKAGES".into(), nuget.path.clone())));
        assert_eq!(calls[0].remove_prefixes, vec!["DOTNET_", "COMPLUS_", "CORECLR_", "COREHOST_", "NUGET_", "MSBUILD"]);
        assert!(calls[0].env.contains(&("DOTNET_NOLOGO".into(), "1".into())));
        let pip = calls[1].args.clone();
        assert_eq!(pip[..3], ["--isolated".to_string(), "cache".to_string(), "purge".to_string()]);
        assert_eq!(pip[3..], ["--cache-dir".to_string(), scanned(&e, "pip").path]);
        assert_eq!(calls[1].remove_prefixes, vec!["PIP_", "PYTHON"]);
    }

    #[test]
    fn tool_failure_or_timeout_deletes_nothing() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        let cache = root.join("Local/npm-cache");
        write(&cache.join("a.bin"), 10);
        let c = scanned(&e, "npm");
        let (t, _) = tools_running(&["npm"], |_| Ok(exit(1, "npm ERR! boom\n\n")));
        assert_eq!(
            source(&e, t, quiet()).clean(&c, false),
            CleanOutcome::Failed { reason: "npm failed (exit code 1): npm ERR! boom".into() }
        );
        let (t, _) = tools_running(&["npm"], |_| Err(ProcError::TimedOut));
        assert_eq!(source(&e, t, quiet()).clean(&c, false), CleanOutcome::Failed { reason: "npm timed out".into() });
        assert!(cache.join("a.bin").exists());
    }

    #[test]
    fn missing_tool_falls_back_to_deleting_only_where_allowed() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a.bin"), 10);
        write(&root.join("Local/pnpm/store/v3/a.bin"), 10);
        let (npm, pnpm) = (scanned(&e, "npm"), scanned(&e, "pnpm"));
        let (t, calls) = tools(&[]);
        let src = source(&e, t, quiet());
        assert!(matches!(src.clean(&npm, false), CleanOutcome::Freed { .. }));
        assert!(!root.join("Local/npm-cache").exists());
        assert!(matches!(&src.clean(&pnpm, false), CleanOutcome::Skipped { reason } if reason.contains("never deletes")));
        assert!(root.join("Local/pnpm/store/v3/a.bin").exists());
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn tool_vanishing_before_it_runs_counts_as_not_installed() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/pnpm/store/v3/a.bin"), 10);
        write(&root.join("Local/Yarn/Cache/a.bin"), 10);
        let (pnpm, yarn) = (scanned(&e, "pnpm"), scanned(&e, "yarn"));
        let (t, _) = tools_running(ALL_TOOLS, |_| Err(ProcError::NotFound));
        let src = source(&e, t, quiet());
        assert!(matches!(src.clean(&pnpm, false), CleanOutcome::Skipped { .. }));
        assert!(root.join("Local/pnpm/store/v3/a.bin").exists());
        assert!(matches!(src.clean(&yarn, false), CleanOutcome::Freed { .. }));
        assert!(!root.join("Local/Yarn/Cache").exists());
    }

    #[test]
    fn folder_caches_delete_only_their_own_subfolder() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        let cargo = root.join("me/.cargo");
        write(&cargo.join("registry/cache/c.crate"), 50_000);
        write(&cargo.join("registry/index/i"), 10);
        write(&cargo.join("registry/src/s.rs"), 10);
        write(&cargo.join("bin/cargo.exe"), 10);
        write(&root.join("me/.gradle/caches/x.jar"), 10);
        write(&root.join("me/.gradle/wrapper/w.jar"), 10);
        let (t, calls) = tools(ALL_TOOLS);
        let src = source(&e, t, quiet());
        let out = src.clean(&scanned(&e, "cargo-registry-cache"), false);
        assert!(matches!(out, CleanOutcome::Freed { bytes } if bytes >= 50_000), "{out:?}");
        assert!(matches!(src.clean(&scanned(&e, "gradle"), false), CleanOutcome::Freed { .. }));
        assert!(!cargo.join("registry/cache").exists());
        for keep in ["registry/index/i", "registry/src/s.rs", "bin/cargo.exe"] {
            assert!(cargo.join(keep).exists(), "{keep}");
        }
        assert!(!root.join("me/.gradle/caches").exists());
        assert!(root.join("me/.gradle/wrapper/w.jar").exists());
        let aside = |d: &Path| fs::read_dir(d).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains("sweep-deleting"));
        assert!(!aside(&cargo.join("registry")) && !aside(&root.join("me/.gradle")), "nothing left aside");
        assert!(calls.lock().unwrap().is_empty(), "no tool for folder caches");
    }

    #[test]
    fn cargo_checkouts_with_git_inside_are_cleaned_other_caches_are_not() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("me/.cargo/git/checkouts/dep-1/abc/.git/HEAD"), 10);
        write(&root.join("Local/npm-cache/a"), 10);
        let (co, npm) = (scanned(&e, "cargo-git-checkouts"), scanned(&e, "npm"));
        write(&root.join("Local/npm-cache/sub/.git/HEAD"), 10); // appears after the scan
        let src = source(&e, tools(ALL_TOOLS).0, quiet());
        assert!(matches!(src.clean(&co, false), CleanOutcome::Freed { .. }));
        assert_eq!(src.clean(&npm, false), CleanOutcome::Skipped { reason: "Contains a git repository".into() });
        assert!(root.join("Local/npm-cache/a").exists());
    }

    #[test]
    fn unreadable_subfolder_since_the_scan_is_skipped() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("me/.gradle/caches/a"), 10);
        fs::create_dir_all(root.join("me/.gradle/caches/sub")).unwrap();
        let c = scanned(&e, "gradle");
        let _deny = Deny::new(&root.join("me/.gradle/caches/sub"), "RD");
        let out = source(&e, tools(ALL_TOOLS).0, quiet()).clean(&c, false);
        assert_eq!(out, CleanOutcome::Skipped { reason: "Part of it can't be read".into() });
        assert!(root.join("me/.gradle/caches/a").exists());
    }

    #[test]
    fn dry_run_runs_nothing_and_deletes_nothing() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a.bin"), 50_000);
        write(&root.join("me/.gradle/caches/a"), 10);
        let (t, calls) = tools(ALL_TOOLS);
        let src = source(&e, t, quiet());
        assert!(matches!(src.clean(&scanned(&e, "npm"), true), CleanOutcome::DryRun { bytes, .. } if bytes >= 50_000));
        assert!(matches!(src.clean(&scanned(&e, "gradle"), true), CleanOutcome::DryRun { .. }));
        assert!(calls.lock().unwrap().is_empty());
        assert!(root.join("Local/npm-cache/a.bin").exists());
        assert!(root.join("me/.gradle/caches/a").exists());
    }

    #[test]
    fn a_pnpm_dry_run_says_the_prune_frees_less_than_the_store() {
        // The dry run can only report the store's size; a prune frees only
        // what no project uses. Other caches carry no such note.
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/pnpm/store/a.bin"), 50_000);
        write(&root.join("Local/npm-cache/a.bin"), 10);
        let (t, calls) = tools(ALL_TOOLS);
        let src = source(&e, t, quiet());
        match src.clean(&scanned(&e, "pnpm"), true) {
            CleanOutcome::DryRun { bytes, note: Some(n) } => {
                assert!(bytes >= 50_000);
                assert!(n.contains("only what no project uses"), "{n}");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(src.clean(&scanned(&e, "npm"), true), CleanOutcome::DryRun { note: None, .. }));
        assert!(calls.lock().unwrap().is_empty());
        assert!(root.join("Local/pnpm/store/a.bin").exists());
    }

    #[test]
    fn dry_run_outcomes_without_a_note_serialize_as_before() {
        let plain = CleanOutcome::DryRun { bytes: 5, note: None };
        assert_eq!(serde_json::to_string(&plain).unwrap(), r#"{"status":"dryRun","bytes":5}"#);
        let noted = CleanOutcome::DryRun { bytes: 5, note: Some("n".into()) };
        assert_eq!(serde_json::to_string(&noted).unwrap(), r#"{"status":"dryRun","bytes":5,"note":"n"}"#);
    }

    #[test]
    fn location_change_swap_busy_or_exclusion_since_the_scan_is_skipped() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a"), 10);
        write(&root.join("me/.cargo/registry/cache/a"), 10);
        let (npm, cargo) = (scanned(&e, "npm"), scanned(&e, "cargo-registry-cache"));
        let skipped = |r: &str| CleanOutcome::Skipped { reason: r.into() };

        let moved = CacheEnv { local_app_data: Some(root.join("Local2")), ..e.clone() };
        assert_eq!(source(&moved, tools(ALL_TOOLS).0, quiet()).clean(&npm, false), skipped("Cache location changed since the scan"));
        let unset = CacheEnv { local_app_data: None, ..e.clone() };
        assert_eq!(source(&unset, tools(ALL_TOOLS).0, quiet()).clean(&npm, false), skipped("Cache location is no longer set"));

        let busy = Ok(vec![p("rustc.exe", None)]);
        assert_eq!(source(&e, tools(ALL_TOOLS).0, busy).clean(&cargo, false), skipped("Cargo or rustc is running"));

        let user = SkipSet::user_only(&[], &["npm-cache".into()]);
        assert_eq!(source_with(&e, user, tools(ALL_TOOLS).0, quiet()).clean(&npm, false), skipped("Excluded by you"));

        fs::rename(root.join("Local/npm-cache"), root.join("Local/old")).unwrap();
        junction(&root.join("Local").join("npm-cache"), &root.join("Local").join("old"));
        assert_eq!(source(&e, tools(ALL_TOOLS).0, quiet()).clean(&npm, false), skipped("Moved or replaced since the scan"));
        assert!(root.join("Local/old/a").exists());
        assert!(root.join("me/.cargo/registry/cache/a").exists());
    }

    #[test]
    fn a_link_inside_a_tool_cleaned_cache_stops_the_tool() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("precious").join("keep.txt"), 10);
        let http = root.join("Local").join("pip").join("Cache").join("http");
        fs::create_dir_all(&http).unwrap();
        let c = scanned(&e, "pip");
        junction(&http.join("link"), &root.join("precious")); // appears after the scan
        let (t, calls) = tools(ALL_TOOLS);
        let out = source(&e, t, quiet()).clean(&c, false);
        assert_eq!(out, CleanOutcome::Skipped { reason: "Contains a link; Sweep won't let a tool clean it".into() });
        assert!(calls.lock().unwrap().is_empty());
        assert!(root.join("precious").join("keep.txt").exists());
    }

    #[test]
    fn a_tool_that_fails_part_way_reports_partial() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        let cache = root.join("Local").join("npm-cache");
        write(&cache.join("_cacache").join("a.bin"), 100_000);
        write(&cache.join("_logs").join("l.txt"), 10);
        let c = scanned(&e, "npm");
        let (t, _) = tools_running(&["npm"], |args| {
            fs::remove_dir_all(Path::new(args.last().unwrap()).join("_cacache")).unwrap();
            Ok(exit(1, "EPERM"))
        });
        let out = source(&e, t, quiet()).clean(&c, false);
        assert!(
            matches!(&out, CleanOutcome::Partial { freed, reason } if *freed >= 100_000 && reason.contains("EPERM")),
            "{out:?}"
        );
    }

    #[test]
    fn no_system_folder_means_no_tool_run() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local").join("npm-cache").join("a"), 10);
        let c = scanned(&e, "npm");
        for sys in [
            None,
            Some(PathBuf::from(r"\\srv\share\Windows")),
            Some(PathBuf::from("Windows")),
            Some(root.join("missing")),
        ] {
            let (t, calls) = tools(ALL_TOOLS);
            let bad_sys = CacheEnv { system_root: sys.clone(), ..e.clone() };
            assert_eq!(
                source(&bad_sys, t, quiet()).clean(&c, false),
                CleanOutcome::Skipped { reason: "Can't find a safe folder to run npm in".into() },
                "{sys:?}"
            );
            assert!(calls.lock().unwrap().is_empty());
        }
        assert!(root.join("Local").join("npm-cache").join("a").exists());
    }

    #[test]
    fn a_tool_whose_environment_cant_be_cleared_deletes_nothing() {
        // `SystemTools::run` refuses (ProcError::Io) when a variable of the
        // tool's families can't be removed by name: Failed, never a fallback.
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a.bin"), 10);
        let c = scanned(&e, "npm");
        let (t, _) = tools_running(&["npm"], |_| {
            Err(ProcError::Io(std::io::Error::other("can't clear environment variable NODE_?")))
        });
        let out = source(&e, t, quiet()).clean(&c, false);
        assert!(matches!(&out, CleanOutcome::Failed { reason } if reason.contains("can't clear")), "{out:?}");
        assert!(root.join("Local/npm-cache/a.bin").exists());
    }

    #[test]
    fn a_folder_swapped_while_the_tool_runs_is_reported() {
        // Decision 22's accepted window: not prevented, but never reported
        // as a success.
        let (_t, root) = tmp();
        let e = temp_env(&root);
        let cache = root.join("Local").join("npm-cache");
        write(&cache.join("a.bin"), 10);
        write(&root.join("precious").join("keep.txt"), 10);
        let c = scanned(&e, "npm");
        let (at, old, precious) = (cache.clone(), root.join("Local").join("old"), root.join("precious"));
        let (t, _) = tools_running(&["npm"], move |_| {
            fs::rename(&at, &old).unwrap();
            junction(&at, &precious);
            Ok(exit(0, ""))
        });
        let out = source(&e, t, quiet()).clean(&c, false);
        assert!(matches!(&out, CleanOutcome::Failed { reason } if reason.contains("while npm ran")), "{out:?}");
        assert!(root.join("precious").join("keep.txt").exists());
    }

    #[test]
    fn a_folder_gone_behind_a_swapped_in_parent_link_is_reported() {
        // The tool ran, and the cache path no longer exists because its
        // parent became a link: never reported as freed.
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local").join("npm-cache").join("a.bin"), 10);
        fs::create_dir_all(root.join("elsewhere")).unwrap();
        let c = scanned(&e, "npm");
        let (local, old, elsewhere) = (root.join("Local"), root.join("Local-old"), root.join("elsewhere"));
        let (t, _) = tools_running(&["npm"], move |_| {
            fs::rename(&local, &old).unwrap();
            junction(&local, &elsewhere);
            Ok(exit(0, ""))
        });
        let out = source(&e, t, quiet()).clean(&c, false);
        let at = root.join("Local").join("npm-cache");
        assert_eq!(
            out,
            CleanOutcome::Failed { reason: format!("Inside a link or cloud folder while npm ran; check {}", at.display()) }
        );
        assert!(root.join("Local-old").join("npm-cache").join("a.bin").exists());
    }

    #[test]
    fn the_fallback_delete_rechecks_the_folder_first() {
        // Yarn vanished while starting; meanwhile the parent became a link to
        // a look-alike: the fallback must not move anything.
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local").join("Yarn").join("Cache").join("a.bin"), 10);
        write(&root.join("elsewhere").join("Yarn").join("Cache").join("keep.bin"), 10);
        let c = scanned(&e, "yarn");
        let (local, old, elsewhere) = (root.join("Local"), root.join("Local-old"), root.join("elsewhere"));
        let (t, _) = tools_running(ALL_TOOLS, move |_| {
            fs::rename(&local, &old).unwrap();
            junction(&local, &elsewhere);
            Err(ProcError::NotFound)
        });
        let out = source(&e, t, quiet()).clean(&c, false);
        assert_eq!(out, CleanOutcome::Skipped { reason: "Moved or replaced since the scan".into() });
        assert!(root.join("elsewhere").join("Yarn").join("Cache").join("keep.bin").exists());
        assert!(root.join("Local-old").join("Yarn").join("Cache").join("a.bin").exists());
    }

    #[test]
    fn the_location_must_match_exactly_but_for_ascii_case() {
        // `to_lowercase` would fold the Kelvin sign into `k`; NTFS keeps them
        // apart, so they are different folders.
        let (_t, root) = tmp();
        let e = CacheEnv { local_app_data: Some(root.join("Kit")), ..temp_env(&root) };
        write(&root.join("Kit").join("npm-cache").join("a.bin"), 10);
        let c = scanned(&e, "npm");
        let src = source(&e, tools(ALL_TOOLS).0, quiet());
        let mut kelvin = c.clone();
        kelvin.path = root.join("\u{212A}it").join("npm-cache").to_string_lossy().into_owned();
        assert_eq!(src.clean(&kelvin, true), CleanOutcome::Skipped { reason: "Cache location changed since the scan".into() });
        let mut upper = c.clone();
        upper.path = root.join("KIT").join("NPM-CACHE").to_string_lossy().into_owned();
        assert!(matches!(src.clean(&upper, true), CleanOutcome::DryRun { .. }), "ASCII case still matches");
    }

    #[test]
    fn a_row_that_is_not_eligible_is_never_cleaned() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local").join("npm-cache").join("a.bin"), 10);
        let mut c = scanned(&e, "npm");
        c.eligible = false;
        let (t, calls) = tools(ALL_TOOLS);
        assert_eq!(source(&e, t, quiet()).clean(&c, false), CleanOutcome::Skipped { reason: "Not eligible".into() });
        assert!(calls.lock().unwrap().is_empty());
        assert!(root.join("Local").join("npm-cache").join("a.bin").exists());
    }

    #[test]
    fn yarn_ignores_profile_rc_files() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/Yarn/Cache/a"), 10);
        let (t, calls) = tools(ALL_TOOLS);
        source(&e, t, quiet()).clean(&scanned(&e, "yarn"), false);
        assert_eq!(calls.lock().unwrap()[0].args[0], "--no-default-rc");
    }

    #[test]
    fn unknown_cache_id_is_skipped() {
        let (_t, root) = tmp();
        let e = temp_env(&root);
        write(&root.join("Local/npm-cache/a"), 10);
        let mut c = scanned(&e, "npm");
        c.id = "cache:nope".into();
        assert_eq!(
            source(&e, tools(ALL_TOOLS).0, quiet()).clean(&c, false),
            CleanOutcome::Skipped { reason: "Not a known cache".into() }
        );
        assert!(root.join("Local/npm-cache/a").exists());
    }
}
