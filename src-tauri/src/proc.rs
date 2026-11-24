//! Run a helper program: no console window, captured output, a timeout.

use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::Path;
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

#[cfg(test)]
mod tests {
    use super::*;

    const NO_ARGS: [&str; 0] = [];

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
}
