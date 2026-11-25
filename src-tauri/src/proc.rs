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
/// How long a tool's output may stay open after the tool itself exited (a
/// grandchild holding the pipes) before the job is ended.
const TOOL_PIPE_WAIT: Duration = Duration::from_secs(3);

/// What to do when the child has exited but its output pipes stay open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterExit {
    /// The output is parsed (git): incomplete output is never a result, so
    /// wait up to the deadline, then `TimedOut`.
    CompleteOutput,
    /// Only the exit status matters (cache tools): wait `TOOL_PIPE_WAIT`,
    /// then end the job and return the status with the output read so far.
    StatusOnly,
}

thread_local! {
    /// Set on a daily scan's worker threads (`background::pool`): programs
    /// they start (git) run below normal priority.
    static BACKGROUND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Programs this thread starts from now on run below normal priority.
pub fn mark_background_thread() {
    BACKGROUND.with(|b| b.set(true));
}

pub fn on_background_thread() -> bool {
    BACKGROUND.with(|b| b.get())
}

/// No console window, ever; below normal priority from a background thread.
#[cfg(windows)]
fn creation_flags(background: bool) -> u32 {
    let below = if background { crate::platform::BELOW_NORMAL_PRIORITY_CLASS } else { 0 };
    crate::platform::CREATE_NO_WINDOW | below
}

fn command<I, S>(program: &OsStr, args: I, cwd: Option<&Path>, env: &[(&str, &str)], remove_env: &[&str]) -> Command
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
        cmd.creation_flags(creation_flags(on_background_thread()));
    }
    cmd
}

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
    let cmd = command(OsStr::new(program), args, cwd, env, remove_env);
    wait_output(cmd, timeout, AfterExit::CompleteOutput)
}

fn wait_output(cmd: Command, timeout: Duration, after_exit: AfterExit) -> Result<Output, ProcError> {
    wait_output_with(cmd, timeout, after_exit, Job::adopt)
}

/// `wait_output` with the job creation passed in (`adopt`), so a test can
/// stand in for a job that couldn't be created.
fn wait_output_with(
    mut cmd: Command,
    timeout: Duration,
    after_exit: AfterExit,
    adopt: fn(&std::process::Child) -> Option<Job>,
) -> Result<Output, ProcError> {
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(ProcError::NotFound),
        Err(e) => return Err(ProcError::Io(e)),
    };
    let job = adopt(&child);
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
    // A grandchild may still hold the pipes open: bound the reads, with a
    // short grace so a child exiting right at the deadline still has its
    // output collected.
    let read_until = match after_exit {
        AfterExit::CompleteOutput => deadline,
        AfterExit::StatusOnly => Instant::now() + TOOL_PIPE_WAIT,
    };
    let wait = |rx: &Receiver<Vec<u8>>, until: Instant| {
        rx.recv_timeout(until.saturating_duration_since(Instant::now()).max(READ_GRACE))
    };
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let mut pending = Vec::new();
    for (rx, buf) in [(out, &mut stdout), (err, &mut stderr)] {
        let Some(rx) = rx else { continue };
        match wait(&rx, read_until) {
            Ok(v) => *buf = v,
            Err(RecvTimeoutError::Timeout) => pending.push((rx, buf)),
            Err(RecvTimeoutError::Disconnected) => {}
        }
    }
    if !pending.is_empty() {
        // End the grandchildren; their pipes then close.
        if let Some(j) = &job {
            j.terminate();
        }
        if after_exit == AfterExit::CompleteOutput {
            return Err(ProcError::TimedOut);
        }
        // Without a job the grandchildren can't be ended: something the tool
        // started may still be changing the folder, so its status can't stand.
        if job.is_none() {
            return Err(ProcError::Io(io::Error::other("a helper it started is still running")));
        }
        // The tool itself finished: its status stands. Collect what the
        // ended grandchildren leave in the pipes, briefly.
        let until = Instant::now() + Duration::from_secs(1);
        for (rx, buf) in pending {
            if let Ok(v) = wait(&rx, until) {
                *buf = v;
            }
        }
    }
    Ok(Output { code: status.code(), stdout, stderr })
}

/// How long a cache-cleaning tool may run (spec: clean commands, 15 min).
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// How long a tool may take to say which version it is.
pub const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

/// Find `name` on `PATH`: in each folder in turn, `name.exe`, then
/// `name.cmd`, then `name.bat` (npm, pnpm and yarn install `.cmd` shims).
/// This is Sweep's own order, not a command prompt's (which follows
/// `PATHEXT`: `.bat` before `.cmd`). Only the entries `search_path` keeps are
/// searched.
pub fn which(name: &str) -> Option<PathBuf> {
    which_in(name, &std::env::var_os("PATH")?)
}

pub fn which_in(name: &str, path_var: &OsStr) -> Option<PathBuf> {
    search_path(path_var)
        .into_iter()
        .flat_map(|d| ["exe", "cmd", "bat"].map(|ext| d.join(format!("{name}.{ext}"))))
        .find(|p| present(std::fs::metadata(p).map(|m| m.is_file())))
}

/// The `PATH` entries Sweep searches, and the only ones a tool inherits:
/// absolute (a relative entry would resolve against the working folder), not
/// inside a project (`inside_a_project`) and not a virtualenv's folder.
fn search_path(path_var: &OsStr) -> Vec<PathBuf> {
    std::env::split_paths(path_var)
        .filter(|d| d.is_absolute() && !inside_a_project(d) && !in_a_virtualenv(d))
        .collect()
}

/// `PATH` for a tool: `search_path`'s entries, so a shim's own `node`
/// lookup can't reach `node_modules\.bin`. An entry that can't be written
/// back into a `PATH` (a `;` or `"` in it) is left out.
fn tool_path(path_var: Option<&OsStr>) -> OsString {
    let entries = path_var.map(search_path).unwrap_or_default();
    let ok = entries.into_iter().filter(|d| {
        let s = d.to_string_lossy();
        !s.contains(';') && !s.contains('"')
    });
    std::env::join_paths(ok).unwrap_or_default()
}

/// A `PATH` entry that is repository content: a `node_modules` folder
/// (`npm run` puts `node_modules\.bin` first) or a virtualenv (`.venv`,
/// `venv`). A tool found there could be a project's own script.
fn inside_a_project(dir: &Path) -> bool {
    dir.components().any(|c| {
        let n = c.as_os_str().to_string_lossy();
        ["node_modules", ".venv", "venv"].iter().any(|x| n.eq_ignore_ascii_case(x))
    })
}

/// A virtualenv's `Scripts` folder, whatever the env is called: its parent
/// holds `pyvenv.cfg`. If that can't be checked, it counts as one.
fn in_a_virtualenv(dir: &Path) -> bool {
    dir.parent().is_some_and(|p| {
        !std::fs::symlink_metadata(p.join("pyvenv.cfg")).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    })
}

/// Is there a program here? Only "not found" means no: any other error
/// counts as present, so the clean fails instead of deleting by hand.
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

/// A `.cmd`/`.bat` program, which std runs through `cmd.exe`. Like std,
/// trailing dots and spaces are ignored (`x.cmd.` and `x.cmd ` are batch).
fn is_batch(program: &Path) -> bool {
    let Some(name) = program.file_name() else { return false };
    let name = name.to_string_lossy();
    let name = name.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    name.ends_with(".cmd") || name.ends_with(".bat")
}

/// Finding and running the tools that clean caches. A trait so tests can
/// stand in for npm, pnpm, yarn, pip and dotnet.
pub trait Tools: Send + Sync {
    fn find(&self, name: &str) -> Option<PathBuf>;
    /// `run_for` with `TOOL_TIMEOUT` (tests).
    #[cfg(test)]
    fn run(
        &self,
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(&str, &str)],
        remove_prefixes: &[&str],
    ) -> Result<Output, ProcError> {
        self.run_for(program, args, cwd, env, remove_prefixes, TOOL_TIMEOUT)
    }
    /// Run `program` (a path from `find`) in `cwd` for at most `timeout`
    /// (`TOOL_TIMEOUT` for a clean, `VERSION_TIMEOUT` to ask its version), no
    /// console window, every inherited variable starting with one of
    /// `remove_prefixes` removed, then `env` set, and `PATH` cut down to the
    /// entries `which` searches. Once the program exits, its status is the
    /// result: a grandchild still holding its output is ended shortly after.
    fn run_for(
        &self,
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(&str, &str)],
        remove_prefixes: &[&str],
        timeout: Duration,
    ) -> Result<Output, ProcError>;
}

pub struct SystemTools;

impl Tools for SystemTools {
    fn find(&self, name: &str) -> Option<PathBuf> {
        which(name)
    }

    fn run_for(
        &self,
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(&str, &str)],
        remove_prefixes: &[&str],
        timeout: Duration,
    ) -> Result<Output, ProcError> {
        run_tool(program, args, cwd, env, remove_prefixes, std::env::var_os("PATH").as_deref(), timeout)
    }
}

fn refuse(why: &str) -> ProcError {
    ProcError::Io(io::Error::new(io::ErrorKind::InvalidInput, why))
}

/// `SystemTools::run_for` with the inherited `PATH` passed in (`path_var`).
fn run_tool(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(&str, &str)],
    remove_prefixes: &[&str],
    path_var: Option<&OsStr>,
    timeout: Duration,
) -> Result<Output, ProcError> {
    // std (Rust >= 1.77) runs `.cmd`/`.bat` as `cmd.exe /e:ON /v:OFF /d /c`
    // (`/d`: no registry AutoRun) with escaped arguments: each is quoted,
    // `%` is neutralised, and an argument it can't escape is refused
    // (`InvalidInput`). `/v:OFF` makes `!` plain text. The script path itself
    // is only quoted, which stops `& | < > ^ ( )` but not `%VAR%` expansion,
    // so a path containing `%` is refused, whatever its extension (std treats
    // `x.cmd.` and `x.cmd ` as batch too). A `"` in an argument is refused for
    // a batch program: cmd.exe's quoting can't carry it safely.
    let Some(p) = program.to_str() else {
        return Err(ProcError::Io(io::Error::other("program path is not valid Unicode")));
    };
    if !program.is_absolute() {
        return Err(ProcError::Io(io::Error::other("program path is not absolute")));
    }
    if p.contains('%') {
        return Err(refuse("program path contains % and would be expanded by cmd.exe"));
    }
    if is_batch(program) && args.iter().any(|a| a.contains('"')) {
        return Err(refuse("an argument contains a double quote and the program is a batch file"));
    }
    #[cfg(test)]
    let _env = crate::testutil::env_read_guard();
    let names = names_with_prefixes(std::env::vars_os().map(|(k, _)| k), remove_prefixes)
        .map_err(|e| ProcError::Io(io::Error::other(e)))?;
    let remove: Vec<&str> = names.iter().map(String::as_str).collect();
    // `command` removes first, then sets `env`: a pin like `NUGET_PACKAGES`
    // survives the `NUGET_` family being cleared.
    let mut cmd = command(OsStr::new(p), args, Some(cwd), env, &remove);
    cmd.env("PATH", tool_path(path_var));
    wait_output(cmd, timeout, AfterExit::StatusOnly)
}

pub fn exit_text(code: Option<i32>) -> String {
    code.map_or_else(|| "no exit code".to_string(), |c| format!("exit code {c}"))
}

/// The last non-empty line of a tool's error output, at most 200 characters.
pub fn last_line(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no message");
    line.chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_ARGS: [&str; 0] = [];

    #[test]
    fn last_line_and_exit_text_read_like_before() {
        assert_eq!(last_line(b"first

Error: nope  

"), "Error: nope");
        assert_eq!(last_line(b""), "no message");
        assert_eq!(last_line("x".repeat(300).as_bytes()).len(), 200);
        assert_eq!(exit_text(Some(1)), "exit code 1");
        assert_eq!(exit_text(None), "no exit code");
    }

    use crate::testutil::{tmp, with_env, write};
    use std::fs;
    use std::os::windows::ffi::OsStringExt;

    #[cfg(windows)]
    #[test]
    fn creation_flags_add_below_normal_only_on_background_threads() {
        use crate::platform::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};
        assert_eq!(creation_flags(false), CREATE_NO_WINDOW);
        assert_eq!(creation_flags(true), CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }

    #[test]
    fn the_background_mark_is_per_thread() {
        let marked = std::thread::spawn(|| {
            mark_background_thread();
            on_background_thread()
        })
        .join()
        .unwrap();
        assert!(marked);
        let other = std::thread::spawn(on_background_thread).join().unwrap();
        assert!(!other, "a fresh thread is not marked");
    }

    #[cfg(windows)]
    #[test]
    fn a_program_started_from_a_background_thread_runs_below_normal() {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Threading::GetPriorityClass;
        let class = |background: bool| {
            std::thread::spawn(move || {
                if background {
                    mark_background_thread();
                }
                let mut child = command(OsStr::new("cmd"), ["/c", "ping -n 3 127.0.0.1 >nul"], None, &[], &[])
                    .spawn()
                    .expect("cmd starts");
                let class = unsafe { GetPriorityClass(HANDLE(child.as_raw_handle())) };
                let _ = child.kill();
                let _ = child.wait();
                class
            })
            .join()
            .unwrap()
        };
        assert_eq!(class(true), crate::platform::BELOW_NORMAL_PRIORITY_CLASS);
        // Unmarked: the child gets this process's class, whatever `cargo test` runs at.
        let ours = unsafe { GetPriorityClass(windows::Win32::System::Threading::GetCurrentProcess()) };
        assert_eq!(class(false), ours);
    }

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
    fn a_tool_run_keeps_to_its_time_limit() {
        let (_t, root) = tmp();
        let shim = root.join("shim.cmd");
        fs::write(&shim, "@ping -n 30 127.0.0.1 >nul\r\n").unwrap();
        let t = Instant::now();
        let r = SystemTools.run_for(&shim, &[], &root, &[], &[], Duration::from_secs(1));
        assert!(matches!(r, Err(ProcError::TimedOut)), "{:?}", r.as_ref().map(|o| o.code));
        assert!(t.elapsed() < Duration::from_secs(10), "took {:?}", t.elapsed());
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
        // cmd exits at once; the background ping inherits stdout and keeps it
        // open. `run` (git) parses the output, so incomplete output is an
        // error, never a result.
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
    fn a_tool_whose_grandchild_outlives_it_without_a_job_is_an_error() {
        // No job: the grandchild holding the pipes can't be ended, so the
        // helper is still running and the tool's status can't be trusted.
        let (_t, root) = tmp();
        let shim = root.join("shim.cmd");
        fs::write(&shim, "@start /b ping -n 8 127.0.0.1\r\n@exit /b 0\r\n").unwrap();
        let cmd = command(shim.as_os_str(), NO_ARGS, Some(&root), &[], &[]);
        let r = wait_output_with(cmd, Duration::from_secs(60), AfterExit::StatusOnly, |_| None);
        assert!(matches!(&r, Err(ProcError::Io(e)) if e.to_string().contains("still running")), "{:?}", r.as_ref().map(|o| o.code));
    }

    #[test]
    fn a_tool_whose_grandchild_holds_the_pipe_returns_its_status_promptly() {
        // The shim exits at once with code 3; the background ping inherits
        // stdout and keeps it open. A lingering grandchild must not turn the
        // tool's result into a timeout, nor hold the clean for the whole
        // 15 minutes: the job is ended a few seconds after the tool exits.
        let (_t, root) = tmp();
        let shim = root.join("shim.cmd");
        fs::write(&shim, "@echo started\r\n@start /b ping -n 60 127.0.0.1\r\n@exit /b 3\r\n").unwrap();
        let t = Instant::now();
        let o = SystemTools.run(&shim, &[], &root, &[], &[]).unwrap();
        assert_eq!(o.code, Some(3));
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(out.contains("started"), "{out}");
        assert!(t.elapsed() < Duration::from_secs(10), "took {:?}", t.elapsed());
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
        // The trailing backslash must not escape the closing quote: a program
        // parsing its command line (node, python) would merge the arguments.
        // std doubles it, so the program reads `C:\a b\c & d\` back.
        assert!(out.trim_end().ends_with(r#""C:\a b\c & d\\""#), "trailing backslash: {out}");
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
    #[test]
    fn which_skips_any_named_virtualenv() {
        let (_t, root) = tmp();
        let env = root.join("tools-env");
        write(&env.join("pyvenv.cfg"), 1);
        write(&env.join("Scripts").join("pip.exe"), 1);
        write(&root.join("sys").join("pip.exe"), 1);
        let path = std::env::join_paths([env.join("Scripts"), root.join("sys")]).unwrap();
        assert_eq!(which_in("pip", &path), Some(root.join("sys").join("pip.exe")));
    }

    #[test]
    fn tools_get_only_the_path_entries_which_searches() {
        // A shim's own `node` lookup must never reach `node_modules\.bin`.
        let (_t, root) = tmp();
        let shim = root.join("shim.cmd");
        fs::write(&shim, "@echo [%PATH%]\r\n").unwrap();
        let env = root.join("env");
        write(&env.join("pyvenv.cfg"), 1);
        let ok = root.join("ok");
        fs::create_dir_all(&ok).unwrap();
        let path = std::env::join_paths([
            root.join("p").join("node_modules").join(".bin"),
            PathBuf::from("rel"),
            env.join("Scripts"),
            ok.clone(),
        ])
        .unwrap();
        let o = run_tool(&shim, &[], &root, &[], &[], Some(&path), TOOL_TIMEOUT).unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(out.contains(&format!("[{}]", ok.display())), "{out}");
    }

    #[test]
    fn batch_programs_refuse_arguments_with_quotes() {
        let (_t, root) = tmp();
        let shim = root.join("shim.cmd");
        fs::write(&shim, "@type nul>ran.txt\r\n").unwrap();
        let r = SystemTools.run(&shim, &["a\"b".to_string()], &root, &[], &[]);
        assert!(matches!(r, Err(ProcError::Io(ref e)) if e.kind() == io::ErrorKind::InvalidInput), "not refused");
        assert!(!root.join("ran.txt").exists());
    }

    #[test]
    fn percent_in_any_program_path_is_refused() {
        // std runs `x.cmd.` and `x.cmd ` as batch files too.
        let (_t, root) = tmp();
        let dir = root.join("p%SWEEP_SET%q");
        for name in ["tool.exe", "shim.cmd.", "shim.cmd ", "shim"] {
            let r = SystemTools.run(&dir.join(name), &[], &root, &[], &[]);
            assert!(
                matches!(r, Err(ProcError::Io(ref e)) if e.kind() == io::ErrorKind::InvalidInput),
                "{name} not refused"
            );
        }
    }

    #[test]
    fn batch_detection_ignores_trailing_dots_and_spaces() {
        for b in ["x.cmd", "x.CMD", "x.bat", "x.cmd.", "x.cmd ", "x.bat. .", "x.Bat  "] {
            assert!(is_batch(Path::new(b)), "{b}");
        }
        for n in ["x.exe", "x.cmdx", "cmd", "x.cmd.exe"] {
            assert!(!is_batch(Path::new(n)), "{n}");
        }
    }
}
