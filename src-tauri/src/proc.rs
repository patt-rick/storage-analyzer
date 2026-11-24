//! Run a helper program: no console window, captured output, a timeout.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

pub struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug)]
pub enum ProcError {
    NotFound,
    TimedOut,
    Io(io::Error),
}

impl std::fmt::Display for ProcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProcError::NotFound => write!(f, "program not found"),
            ProcError::TimedOut => write!(f, "timed out"),
            ProcError::Io(e) => write!(f, "{e}"),
        }
    }
}

fn drain<R: Read + Send + 'static>(r: Option<R>) -> Option<Receiver<Vec<u8>>> {
    let mut r = r?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = r.read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    Some(rx)
}

/// A Windows job object that kills every process in it when terminated or dropped,
/// so a timeout ends the whole tree (e.g. git.exe launcher -> mingw64 git.exe).
struct Job(#[cfg(windows)] windows::Win32::Foundation::HANDLE);

impl Job {
    /// Create a kill-on-close job and put `child` in it; None if anything fails.
    #[cfg(windows)]
    fn adopt(child: &std::process::Child) -> Option<Job> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::*;
        unsafe {
            let h = CreateJobObjectW(None, windows::core::PCWSTR::null()).ok()?;
            let job = Job(h);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .ok()?;
            AssignProcessToJobObject(h, HANDLE(child.as_raw_handle())).ok()?;
            Some(job)
        }
    }

    #[cfg(not(windows))]
    fn adopt(_child: &std::process::Child) -> Option<Job> {
        None
    }

    /// End every process in the job. False if the OS refused.
    fn terminate(&self) -> bool {
        #[cfg(windows)]
        unsafe {
            windows::Win32::System::JobObjects::TerminateJobObject(self.0, 1).is_ok()
        }
        #[cfg(not(windows))]
        false
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// Kill the whole tree if we have a job, else (or if that fails) just the
/// direct child; then reap it.
fn kill_tree(job: &Option<Job>, child: &mut std::process::Child) {
    let ended = job.as_ref().is_some_and(Job::terminate);
    if !ended {
        let _ = child.kill();
    }
    let _ = child.wait();
}

/// Minimum wait for output after the child exits.
const READ_GRACE: Duration = Duration::from_millis(50);

pub fn run<I, S>(
    program: &str,
    args: I,
    cwd: Option<&Path>,
    env: &[(&str, &str)],
    remove_env: &[&str],
    timeout: Duration,
) -> Result<Output, ProcError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    for k in remove_env {
        cmd.env_remove(k);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::platform::CREATE_NO_WINDOW);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(ProcError::NotFound),
        Err(e) => return Err(ProcError::Io(e)),
    };
    let job = Job::adopt(&child);
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_tree(&job, &mut child);
                    return Err(ProcError::TimedOut);
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                kill_tree(&job, &mut child);
                return Err(ProcError::Io(e));
            }
        }
    };
    // A grandchild may still hold the pipes open: bound the reads by the
    // deadline, with a short grace so a child exiting right at the deadline
    // still has its output collected.
    let mut timed_out = false;
    let mut collect = |rx: Option<Receiver<Vec<u8>>>| match rx {
        None => Vec::new(),
        Some(rx) => match rx.recv_timeout(
            deadline
                .saturating_duration_since(Instant::now())
                .max(READ_GRACE),
        ) {
            Ok(v) => v,
            Err(RecvTimeoutError::Timeout) => {
                timed_out = true;
                Vec::new()
            }
            Err(RecvTimeoutError::Disconnected) => Vec::new(),
        },
    };
    let stdout = collect(out);
    let stderr = collect(err);
    if timed_out {
        if let Some(j) = &job {
            j.terminate();
        }
        return Err(ProcError::TimedOut);
    }
    Ok(Output { code: status.code(), stdout, stderr })
}

/// How long a cache-cleaning tool may run (spec: clean commands, 15 min).
#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// Find `name` on `PATH` the way a command prompt would run it: in each
/// folder in turn, `name.exe`, then `name.cmd`, then `name.bat` (npm, pnpm
/// and yarn install `.cmd` shims). Relative `PATH` entries are skipped (they
/// would resolve against the working folder), and so are entries inside a
/// project (`inside_a_project`).
#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
pub fn which(name: &str) -> Option<PathBuf> {
    which_in(name, &std::env::var_os("PATH")?)
}

#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
pub fn which_in(name: &str, path_var: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path_var)
        .filter(|d| d.is_absolute() && !inside_a_project(d))
        .flat_map(|d| ["exe", "cmd", "bat"].map(|ext| d.join(format!("{name}.{ext}"))))
        .find(|p| present(std::fs::metadata(p).map(|m| m.is_file())))
}

/// A `PATH` entry that is repository content: a `node_modules` folder
/// (`npm run` puts `node_modules\.bin` first) or a virtualenv (`.venv`,
/// `venv`). A tool found there could be a project's own script.
#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
fn inside_a_project(dir: &Path) -> bool {
    dir.components().any(|c| {
        let n = c.as_os_str().to_string_lossy();
        ["node_modules", ".venv", "venv"].iter().any(|x| n.eq_ignore_ascii_case(x))
    })
}

/// Is there a program here? Only "not found" means no: any other error
/// counts as present, so the clean fails instead of deleting by hand.
#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
fn present(file: std::io::Result<bool>) -> bool {
    match file {
        Ok(is_file) => is_file,
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// The names among `vars` that start with any of `prefixes`, compared
/// ASCII case-insensitively (Windows compares variable names that way).
/// Like `git.rs` with `GIT_*`: a whole family is removed, not a hand-written
/// list, so a variable nobody thought of can't reach the tool. A matching
/// name that isn't valid Unicode can't be removed by name: `Err`.
#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
pub fn names_with_prefixes(
    vars: impl IntoIterator<Item = OsString>,
    prefixes: &[&str],
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for k in vars {
        let hit = {
            let name = k.to_string_lossy();
            prefixes
                .iter()
                .any(|p| name.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p)))
        };
        if !hit {
            continue;
        }
        match k.into_string() {
            Ok(s) => out.push(s),
            Err(k) => return Err(format!("can't clear environment variable {}", k.to_string_lossy())),
        }
    }
    Ok(out)
}

/// A `.cmd`/`.bat` program, which std runs through `cmd.exe`.
#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
fn is_batch(program: &Path) -> bool {
    program
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
}

/// Finding and running the tools that clean caches. A trait so tests can
/// stand in for npm, pnpm, yarn, pip and dotnet.
#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
pub trait Tools: Send + Sync {
    fn find(&self, name: &str) -> Option<PathBuf>;
    /// Run `program` (a path from `find`) in `cwd` with `TOOL_TIMEOUT`, no
    /// console window, every inherited variable starting with one of
    /// `remove_prefixes` removed, then `env` set.
    fn run(
        &self,
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(&str, &str)],
        remove_prefixes: &[&str],
    ) -> Result<Output, ProcError>;
}

#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
pub struct SystemTools;

impl Tools for SystemTools {
    fn find(&self, name: &str) -> Option<PathBuf> {
        which(name)
    }

    fn run(
        &self,
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(&str, &str)],
        remove_prefixes: &[&str],
    ) -> Result<Output, ProcError> {
        // std (Rust >= 1.77) runs `.cmd`/`.bat` as `cmd.exe /e:ON /v:OFF /d /c`
        // (`/d`: no registry AutoRun) with escaped arguments: each is quoted,
        // `%` is neutralised, and an argument it can't escape is refused
        // (`InvalidInput`). `/v:OFF` makes `!` plain text. The script path
        // itself is only quoted, which stops `& | < > ^ ( )` but not `%VAR%`
        // expansion, so a batch path containing `%` is refused here rather
        // than run as some other path.
        let Some(p) = program.to_str() else {
            return Err(ProcError::Io(io::Error::other("program path is not valid Unicode")));
        };
        if !program.is_absolute() {
            return Err(ProcError::Io(io::Error::other("program path is not absolute")));
        }
        if is_batch(program) && p.contains('%') {
            return Err(ProcError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "program path contains % and would be expanded by cmd.exe",
            )));
        }
        #[cfg(test)]
        let _env = crate::testutil::env_read_guard();
        let names = names_with_prefixes(std::env::vars_os().map(|(k, _)| k), remove_prefixes)
            .map_err(|e| ProcError::Io(io::Error::other(e)))?;
        let remove: Vec<&str> = names.iter().map(String::as_str).collect();
        // `run` removes first, then sets `env`: a pin like `NUGET_PACKAGES`
        // survives the `NUGET_` family being cleared.
        run(p, args, Some(cwd), env, &remove, TOOL_TIMEOUT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_ARGS: [&str; 0] = [];

    use crate::testutil::{tmp, with_env, write};
    use std::fs;
    use std::os::windows::ffi::OsStringExt;

    #[test]
    fn which_searches_each_folder_for_exe_cmd_bat_and_skips_relative_entries() {
        let (_t, root) = tmp();
        let (a, b) = (root.join("a"), root.join("b"));
        write(&a.join("tool.cmd"), 1);
        write(&a.join("both.cmd"), 1);
        write(&a.join("both.exe"), 1);
        write(&b.join("tool.exe"), 1);
        write(&b.join("other.bat"), 1);
        let path = std::env::join_paths([PathBuf::from("rel"), a.clone(), b.clone()]).unwrap();
        assert_eq!(which_in("tool", &path), Some(a.join("tool.cmd")), "first folder wins");
        assert_eq!(which_in("both", &path), Some(a.join("both.exe")), ".exe before .cmd");
        assert_eq!(which_in("other", &path), Some(b.join("other.bat")));
        assert_eq!(which_in("missing", &path), None);
        let b_first = std::env::join_paths([b.clone(), a.clone()]).unwrap();
        assert_eq!(which_in("tool", &b_first), Some(b.join("tool.exe")));
    }

    #[test]
    fn path_entries_inside_projects_are_never_searched() {
        // `npm run tauri dev` puts `<repo>\node_modules\.bin` first on PATH;
        // an activated venv puts `.venv\Scripts` first. Both are repo content.
        let (_t, root) = tmp();
        let bin = root.join("p").join("node_modules").join(".bin");
        let venv = root.join("q").join(".venv").join("Scripts");
        let venv2 = root.join("r").join("venv").join("Scripts");
        let sys = root.join("sys");
        for d in [&bin, &venv, &venv2, &sys] {
            write(&d.join("npm.cmd"), 1);
        }
        let path = std::env::join_paths([bin, venv, venv2, sys.clone()]).unwrap();
        assert_eq!(which_in("npm", &path), Some(sys.join("npm.cmd")));
    }

    #[test]
    fn a_lookup_error_counts_as_present() {
        // Fail closed: an error other than "not found" must never read as
        // "not installed" (which would let a cache be deleted by hand).
        let nf = std::io::Error::from(std::io::ErrorKind::NotFound);
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(!present(Err(nf)));
        assert!(present(Err(denied)));
    }

    #[test]
    fn cmd_shim_runs_with_spaced_args_in_the_given_folder() {
        let (_t, root) = tmp();
        let shim = root.join("shim.cmd");
        fs::write(&shim, "@echo [%~1] & cd\r\n").unwrap();
        let o = SystemTools.run(&shim, &["a b".to_string()], &root, &[], &[]).unwrap();
        assert_eq!(o.code, Some(0));
        let out = String::from_utf8_lossy(&o.stdout).to_lowercase();
        assert!(out.contains("[a b]"), "{out}");
        assert!(out.contains(&root.to_string_lossy().to_lowercase()), "cwd: {out}");
    }

    #[test]
    fn system_tools_find_uses_path() {
        // cmd.exe is always on PATH on Windows.
        let found = SystemTools.find("cmd").expect("cmd on PATH");
        assert!(found.is_absolute());
        assert!(SystemTools.find("sweep-no-such-tool-xyz").is_none());
    }

    #[test]
    fn prefixes_match_in_any_case_and_odd_names_refuse() {
        let v = |names: &[&str]| names.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            names_with_prefixes(v(&["NODE_OPTIONS", "npm_CONFIG_cache", "PATH", "NODEJS"]), &["NODE_", "npm_config_"]),
            Ok(vec!["NODE_OPTIONS".to_string(), "npm_CONFIG_cache".to_string()])
        );
        assert_eq!(names_with_prefixes(v(&["PATH"]), &[]), Ok(vec![]));
        // A matching name that isn't valid Unicode can't be removed by name.
        let odd = |head: &str| {
            let mut w: Vec<u16> = head.encode_utf16().collect();
            w.push(0xD800);
            OsString::from_wide(&w)
        };
        assert!(names_with_prefixes(vec![odd("NODE_")], &["NODE_"]).is_err());
        assert_eq!(names_with_prefixes(vec![odd("OTHER_")], &["NODE_"]), Ok(vec![]));
    }

    #[test]
    fn tools_lose_inherited_variables_by_prefix() {
        let (_t, root) = tmp();
        let shim = root.join("shim.cmd");
        fs::write(&shim, "@echo [%SWEEP_PFX_GONE%][%SWEEP_SET%]\r\n").unwrap();
        // Set in lower case, removed by an upper-case prefix.
        let o = with_env("sweep_pfx_gone", "present", || {
            SystemTools.run(&shim, &[], &root, &[("SWEEP_SET", "v")], &["SWEEP_PFX_"])
        })
        .unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(out.contains("[][v]"), "{out}");
    }

    #[test]
    fn captures_stdout_and_exit_code() {
        let o = run("cmd", ["/C", "echo hello"], None, &[], &[], Duration::from_secs(10)).unwrap();
        assert_eq!(o.code, Some(0));
        assert!(String::from_utf8_lossy(&o.stdout).contains("hello"));
    }

    #[test]
    fn passes_env_and_cwd_and_removes_env() {
        let t = tempfile::tempdir().unwrap();
        let o = crate::testutil::with_env("SWEEP_GONE", "present", || {
            run(
                "cmd",
                ["/C", "echo %SWEEP_T%;%SWEEP_GONE% & cd"],
                Some(t.path()),
                &[("SWEEP_T", "v42")],
                &["SWEEP_GONE"],
                Duration::from_secs(10),
            )
        })
        .unwrap();
        let s = String::from_utf8_lossy(&o.stdout).to_lowercase();
        assert!(s.contains("v42;%sweep_gone%"), "{s}");
        let dir = t.path().file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(s.contains(&dir), "cwd not applied: {s}");
    }

    #[test]
    fn missing_program_is_not_found() {
        let r = run("sweep-no-such-program-xyz", NO_ARGS, None, &[], &[], Duration::from_secs(5));
        assert!(matches!(r, Err(ProcError::NotFound)));
    }

    #[test]
    fn slow_program_times_out() {
        let r = run("ping", ["-n", "6", "127.0.0.1"], None, &[], &[], Duration::from_millis(300));
        assert!(matches!(r, Err(ProcError::TimedOut)));
    }

    #[test]
    fn timeout_kills_grandchildren_and_returns_promptly() {
        let t = Instant::now();
        let r = run(
            "cmd",
            ["/C", "start /b ping -n 30 127.0.0.1 >nul & ping -n 30 127.0.0.1 >nul"],
            None,
            &[],
            &[],
            Duration::from_millis(500),
        );
        assert!(matches!(r, Err(ProcError::TimedOut)));
        assert!(t.elapsed() < Duration::from_secs(5), "took {:?}", t.elapsed());
    }

    #[test]
    fn exited_child_with_grandchild_holding_the_pipe_times_out_promptly() {
        // cmd exits at once; the background ping inherits stdout and keeps it open.
        let t = Instant::now();
        let r = run(
            "cmd",
            ["/C", "start /b ping -n 30 127.0.0.1"],
            None,
            &[],
            &[],
            Duration::from_secs(1),
        );
        assert!(matches!(r, Err(ProcError::TimedOut)));
        assert!(t.elapsed() < Duration::from_secs(5), "took {:?}", t.elapsed());
    }

    #[test]
    fn cmd_shim_args_with_cmd_metacharacters_stay_literal() {
        // std quotes and escapes each argument for cmd.exe: `&` can't chain
        // a command, `%VAR%` isn't expanded, `!` is plain (`/v:OFF`).
        let (_t, root) = tmp();
        let shim = root.join("shim.cmd");
        fs::write(&shim, "@echo(%*\r\n").unwrap();
        let args: Vec<String> = [
            "x&type nul>pwned.txt",
            "c^d",
            "%SWEEP_META%",
            "!SWEEP_META!",
            "e|f",
            "(g)<h>",
            "C:\\a b\\c & d\\",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let o = with_env("SWEEP_META", "EXPANDED", || {
            SystemTools.run(&shim, &args, &root, &[], &[])
        })
        .unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        assert_eq!(o.code, Some(0), "{out}");
        assert!(!root.join("pwned.txt").exists(), "injected command ran: {out}");
        assert!(!out.contains("EXPANDED"), "variable expanded: {out}");
        for a in ["c^d", "%SWEEP_META%", "!SWEEP_META!", "e|f", "(g)<h>"] {
            assert!(out.contains(a), "{a} not literal: {out}");
        }
    }

    #[test]
    fn cmd_shim_args_std_cannot_escape_are_refused() {
        let (_t, root) = tmp();
        let shim = root.join("shim.cmd");
        fs::write(&shim, "@type nul>ran.txt\r\n").unwrap();
        for bad in ["a\nb", "a\rb"] {
            let r = SystemTools.run(&shim, &[bad.to_string()], &root, &[], &[]);
            assert!(r.is_err(), "{bad:?} accepted");
        }
        assert!(!root.join("ran.txt").exists());
    }

    #[test]
    fn cmd_shim_in_a_folder_with_metacharacters_runs_but_percent_is_refused() {
        let (_t, root) = tmp();
        let odd = root.join("a&b ^c (d)");
        fs::create_dir_all(&odd).unwrap();
        let shim = odd.join("shim.cmd");
        fs::write(&shim, "@echo ok\r\n").unwrap();
        let o = SystemTools.run(&shim, &[], &root, &[], &[]).unwrap();
        assert_eq!(o.code, Some(0));
        assert!(String::from_utf8_lossy(&o.stdout).contains("ok"));

        // Without the refusal, cmd.exe would expand `%SWEEP_SET%` in the
        // script path and run `pxq\shim.cmd` instead.
        let pct = root.join("p%SWEEP_SET%q");
        let other = root.join("pxq");
        for d in [&pct, &other] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(pct.join("shim.cmd"), "@echo fine\r\n").unwrap();
        fs::write(other.join("shim.cmd"), "@type nul>ran.txt\r\n").unwrap();
        let r = SystemTools.run(&pct.join("shim.cmd"), &[], &root, &[("SWEEP_SET", "x")], &[]);
        assert!(
            matches!(r, Err(ProcError::Io(ref e)) if e.kind() == io::ErrorKind::InvalidInput),
            "not refused"
        );
        assert!(!root.join("ran.txt").exists(), "ran a different script");
    }

    #[test]
    fn relative_program_is_refused() {
        let (_t, root) = tmp();
        fs::write(root.join("shim.cmd"), "@type nul>ran.txt\r\n").unwrap();
        let r = SystemTools.run(Path::new("shim.cmd"), &[], &root, &[], &[]);
        assert!(r.is_err());
        assert!(!root.join("ran.txt").exists());
    }

    #[test]
    fn a_folder_named_like_a_program_is_not_one() {
        assert!(present(Ok(true)));
        assert!(!present(Ok(false)));
        let (_t, root) = tmp();
        fs::create_dir_all(root.join("a").join("npm.exe")).unwrap();
        write(&root.join("a").join("npm.cmd"), 1);
        let path = std::env::join_paths([root.join("a")]).unwrap();
        assert_eq!(which_in("npm", &path), Some(root.join("a").join("npm.cmd")));
    }
}
