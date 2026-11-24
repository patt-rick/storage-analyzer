//! Run a helper program: no console window, captured output, a timeout.

use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::{self, JoinHandle};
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

fn drain<R: Read + Send + 'static>(r: Option<R>) -> Option<JoinHandle<Vec<u8>>> {
    let mut r = r?;
    Some(thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = r.read_to_end(&mut buf);
        buf
    }))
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
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    // Reader threads are left to finish on their own.
                    return Err(ProcError::TimedOut);
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(ProcError::Io(e)),
        }
    };
    let join = |h: Option<JoinHandle<Vec<u8>>>| h.and_then(|h| h.join().ok()).unwrap_or_default();
    Ok(Output { code: status.code(), stdout: join(out), stderr: join(err) })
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
        std::env::set_var("SWEEP_GONE", "present");
        let o = run(
            "cmd",
            ["/C", "echo %SWEEP_T%;%SWEEP_GONE% & cd"],
            Some(t.path()),
            &[("SWEEP_T", "v42")],
            &["SWEEP_GONE"],
            Duration::from_secs(10),
        )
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
}
