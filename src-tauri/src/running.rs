//! Which programs are running. Cargo's and Gradle's caches must not be
//! deleted while those tools may be using them.

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
#[derive(Clone, Debug)]
pub struct ProcInfo {
    /// Lowercase executable name, e.g. `cargo.exe`.
    pub name: String,
    /// The command line, or `None` when it can't be read (an elevated or
    /// another user's process).
    pub cmd: Option<String>,
}

#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
pub trait Processes: Send + Sync {
    /// Every running process. `Err` when the list can't be read.
    fn snapshot(&self) -> Result<Vec<ProcInfo>, String>;
}

#[cfg_attr(not(test), allow(dead_code))] // step 2: used from Task 8
pub struct SystemProcesses;

impl Processes for SystemProcesses {
    fn snapshot(&self) -> Result<Vec<ProcInfo>, String> {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::new().with_cmd(UpdateKind::Always),
        );
        let list: Vec<ProcInfo> = sys
            .processes()
            .values()
            .map(|p| ProcInfo {
                name: p.name().to_string_lossy().to_lowercase(),
                cmd: (!p.cmd().is_empty()).then(|| {
                    p.cmd().iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ")
                }),
            })
            .collect();
        // A real system always has processes: an empty list wasn't read.
        if list.is_empty() {
            return Err("Can't list running programs".into());
        }
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_lists_this_test_process_with_its_command_line() {
        let me = std::env::current_exe().unwrap();
        let name = me.file_name().unwrap().to_string_lossy().to_lowercase();
        let list = SystemProcesses.snapshot().unwrap();
        let mine = list.iter().find(|p| p.name == name).expect("own process listed");
        assert!(mine.cmd.is_some(), "own command line readable");
    }
}
