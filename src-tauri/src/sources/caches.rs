//! Global package-manager caches at fixed locations under `%LOCALAPPDATA%`
//! and `%USERPROFILE%`. These sit in tool areas the project walker never
//! enters; a cache is allowed there only at its exact table location,
//! recomputed from the environment at clean time, never by a looser rule.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf, Prefix};

use crate::model::Candidate;
use crate::running::ProcInfo;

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
    pub fn from_vars(get: impl Fn(&str) -> Option<OsString>) -> Self {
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
    name == "cargo.exe" || name == "rustc.exe" || name.starts_with("cargo-")
}

fn is_java(name: &str) -> bool {
    name == "java.exe" || name == "javaw.exe"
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
            .any(|p| is_java(&p.name) && p.cmd.as_deref().is_none_or(|c| c.contains("org.gradle.")))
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
        for cargo in ["cargo.exe", "rustc.exe", "cargo-watch.exe"] {
            assert_eq!(busy_reason(Busy::Cargo, &ok(vec![p(cargo, None)])), Some("Cargo or rustc is running"));
        }
        assert_eq!(busy_reason(Busy::Gradle, &ok(vec![p("cargo.exe", None)])), None);
        let daemon = ok(vec![p("java.exe", Some("java -cp x org.gradle.launcher.daemon.bootstrap.GradleDaemon 8.10"))]);
        assert_eq!(busy_reason(Busy::Gradle, &daemon), Some("A Gradle daemon is running"));
        assert_eq!(busy_reason(Busy::Gradle, &ok(vec![p("java.exe", None)])), Some("A Gradle daemon is running"), "unreadable java counts");
        assert_eq!(busy_reason(Busy::Gradle, &ok(vec![p("javaw.exe", Some("javaw -jar app.jar"))])), None);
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
}
