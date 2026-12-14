use std::path::{Path, PathBuf};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

const MAX_ANCESTOR_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub ppid: Option<u32>,
    /// Resolved executable path, with any Linux ` (deleted)` suffix stripped.
    pub exe: Option<PathBuf>,
    /// Short process name (e.g. `/proc/<pid>/comm` on Linux).
    pub name: Option<String>,
}

impl ProcessInfo {
    /// Executable file name (e.g. `zsh`, `claude`).
    pub fn exe_name(&self) -> Option<&str> {
        self.exe.as_deref()?.file_name()?.to_str()
    }
}

/// Inspect a single process by PID.
pub fn inspect_process(pid: u32) -> Option<ProcessInfo> {
    let mut sys = System::new();
    inspect_pid(&mut sys, pid)
}

/// Inspect the immediate parent of the current process.
pub fn get_parent_process() -> Option<ProcessInfo> {
    inspect_process(get_parent_pid()?)
}

/// Walk ancestor processes of the current process, nearest first (parent, grandparent, ...).
pub fn walk_ancestors() -> impl Iterator<Item = ProcessInfo> {
    let start_pid = get_parent_pid().unwrap_or(0);
    let mut sys = System::new();
    walk_process_tree(start_pid, move |pid| inspect_pid(&mut sys, pid))
}

/// Walk a process tree upward starting at `start_pid` using a custom lookup function.
///
/// Includes PID 1 (which can be an agent process inside a PID namespace) and stops at
/// PID 0, missing lookups, depth limit, or any cycle.
pub fn walk_process_tree(
    start_pid: u32,
    mut inspect: impl FnMut(u32) -> Option<ProcessInfo>,
) -> impl Iterator<Item = ProcessInfo> {
    let mut next_pid = (start_pid > 0).then_some(start_pid);
    let mut visited = Vec::new();

    std::iter::from_fn(move || {
        let pid = next_pid.take()?;
        if visited.len() >= MAX_ANCESTOR_DEPTH || visited.contains(&pid) {
            return None;
        }
        visited.push(pid);

        let info = inspect(pid)?;
        next_pid = info.ppid.filter(|&p| p > 0);
        Some(info)
    })
}

fn get_parent_pid() -> Option<u32> {
    #[cfg(unix)]
    {
        let pid = std::os::unix::process::parent_id();
        (pid > 0).then_some(pid)
    }
    #[cfg(not(unix))]
    {
        inspect_process(std::process::id())?.ppid
    }
}

fn inspect_pid(sys: &mut System, pid: u32) -> Option<ProcessInfo> {
    let target = Pid::from_u32(pid);
    let refresh = ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[target]), false, refresh);

    let proc = sys.process(target)?;
    let ppid = proc.parent().map(Pid::as_u32);
    let exe = proc.exe().map(strip_deleted_suffix);
    let name = proc
        .name()
        .to_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Some(ProcessInfo {
        pid,
        ppid,
        exe,
        name,
    })
}

fn strip_deleted_suffix(path: &Path) -> PathBuf {
    match path.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(stripped) => PathBuf::from(stripped),
        None => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn make_process(pid: u32, ppid: Option<u32>, exe: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            ppid,
            exe: Some(strip_deleted_suffix(Path::new(exe))),
            name: Path::new(exe)
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_owned),
        }
    }

    #[test]
    fn strips_deleted_suffix_from_exe() {
        let info = make_process(10, Some(1), "/usr/bin/fish (deleted)");
        assert_eq!(info.exe.as_deref(), Some(Path::new("/usr/bin/fish")));
        assert_eq!(info.exe_name(), Some("fish"));
    }

    #[test]
    fn walks_ancestor_chain_including_pid_1() {
        let table: HashMap<u32, ProcessInfo> = [
            (100, make_process(100, Some(50), "/bin/bash")),
            (50, make_process(50, Some(10), "/usr/bin/claude")),
            (10, make_process(10, Some(1), "/usr/bin/tmux")),
            (1, make_process(1, Some(0), "/sbin/init")),
        ]
        .into_iter()
        .collect();

        let pids: Vec<u32> = walk_process_tree(100, |pid| table.get(&pid).cloned())
            .map(|p| p.pid)
            .collect();
        assert_eq!(pids, vec![100, 50, 10, 1]);
    }

    #[test]
    fn walks_pid_namespace_rooted_at_pid_1() {
        let table: HashMap<u32, ProcessInfo> = [
            (2, make_process(2, Some(1), "/bin/bash")),
            (1, make_process(1, Some(0), "/usr/bin/codex")),
        ]
        .into_iter()
        .collect();

        let pids: Vec<u32> = walk_process_tree(2, |pid| table.get(&pid).cloned())
            .map(|p| p.pid)
            .collect();
        assert_eq!(pids, vec![2, 1]);
    }

    #[test]
    fn stops_on_cycle() {
        let table: HashMap<u32, ProcessInfo> = [
            (10, make_process(10, Some(20), "/bin/a")),
            (20, make_process(20, Some(10), "/bin/b")),
        ]
        .into_iter()
        .collect();

        let pids: Vec<u32> = walk_process_tree(10, |pid| table.get(&pid).cloned())
            .map(|p| p.pid)
            .collect();
        assert_eq!(pids, vec![10, 20]);
    }

    #[test]
    fn inspects_live_parent_process() {
        let parent = get_parent_process().expect("should inspect live parent process");
        assert!(parent.pid > 0);
        assert!(parent.exe.is_some() || parent.name.is_some());
    }
}
