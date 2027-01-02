//! Process trees: how much memory a program and its children use, and the end of all of them.
//!
//! A browser is a tree of processes. The number the memory limit needs is the sum over the tree,
//! and a scan that ends must leave none of them behind.
use std::io;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, UpdateKind};

/// A process as the list of the system shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    /// Process id.
    pub pid: u32,
    /// The arguments of the command line, joined by one space.
    pub command: String,
}

/// The processes of the computer and what `kind` asks of each. The threads that Linux lists next to
/// them are never read: the list is taken often (every 250 ms by the memory watchdog) and must stay cheap.
fn snapshot(kind: ProcessRefreshKind) -> io::Result<sysinfo::System> {
    let mut system = sysinfo::System::new().map_err(io::Error::other)?;
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, kind.without_tasks());
    Ok(system)
}

/// The processes of the list, without any thread that the system lists next to them.
fn real(system: &sysinfo::System) -> impl Iterator<Item = (&Pid, &sysinfo::Process)> {
    system
        .processes()
        .iter()
        .filter(|(_, process)| process.thread_kind().is_none())
}

/// Every living process in `system` whose ancestor chain contains `root`, including `root` when it
/// still lives.
fn descendants(system: &sysinfo::System, root: u32) -> Vec<Pid> {
    let root = Pid::from_u32(root);
    let mut found = vec![root];
    let mut next = 0;
    while let Some(&parent) = found.get(next) {
        next += 1;
        for (pid, process) in real(system) {
            if process.parent() == Some(parent) && !found.contains(pid) {
                found.push(*pid);
            }
        }
    }
    found
        .into_iter()
        .filter(|pid| system.process(*pid).is_some())
        .collect()
}

/// The process and all its descendants; empty when the process is gone.
fn members(system: &sysinfo::System, root: u32) -> Vec<Pid> {
    if system.process(Pid::from_u32(root)).is_none() {
        return Vec::new();
    }
    descendants(system, root)
}

/// Proportional set size of one process in bytes: shared pages count in part.
#[cfg(target_os = "linux")]
fn physical_bytes(pid: Pid, fallback: u64) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("Pss:"))
                .and_then(|rest| {
                    rest.trim()
                        .trim_end_matches("kB")
                        .trim()
                        .parse::<u64>()
                        .ok()
                })
        })
        .map_or(fallback, |kib| kib * 1024)
}

/// Physical memory of one process in bytes that only this process uses (the private working set
/// on Windows). The working set counts the pages of the system libraries for every process of a
/// tree again, as the resident size does on Linux, so it says about twice too much for a browser.
#[cfg(windows)]
fn physical_bytes(pid: Pid, fallback: u64) -> u64 {
    private_working_set(pid.as_u32()).unwrap_or(fallback)
}

#[cfg(windows)]
fn private_working_set(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    // SAFETY: the handle is checked before its use and closed once; the counters are a plain
    // structure of numbers that the call fills, and `cb` tells it how big the structure is.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut counters: PROCESS_MEMORY_COUNTERS_EX2 = std::mem::zeroed();
        let size = u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>()).ok()?;
        counters.cb = size;
        let filled = GetProcessMemoryInfo(
            handle,
            std::ptr::from_mut(&mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size,
        );
        CloseHandle(handle);
        (filled != 0).then_some(counters.PrivateWorkingSetSize as u64)
    }
}

/// Physical memory of one process in bytes, where no better number is known.
#[cfg(not(any(target_os = "linux", windows)))]
fn physical_bytes(_pid: Pid, fallback: u64) -> u64 {
    fallback
}

/// The physical memory in MiB of the process and all its descendants together: the proportional
/// set size on Linux (`/proc/<pid>/smaps_rollup`), the private working set of each process on Windows.
/// `None` when the process is gone.
///
/// The sum of the resident sizes is not used: pages that processes share would count once for each.
#[must_use]
pub fn tree_memory_mib(pid: u32) -> Option<u64> {
    let system = snapshot(ProcessRefreshKind::nothing().with_memory()).ok()?;
    let tree = members(&system, pid);
    if tree.is_empty() {
        return None;
    }
    let bytes: u64 = tree
        .iter()
        .filter_map(|member| {
            let process = system.process(*member)?;
            Some(physical_bytes(*member, process.memory()))
        })
        .sum();
    Some(bytes / (1024 * 1024))
}

/// Every process of the computer that this user may see, with its command line.
#[must_use]
pub fn processes() -> Vec<Process> {
    let Ok(system) = snapshot(ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always)) else {
        return Vec::new();
    };
    real(&system)
        .map(|(pid, process)| Process {
            pid: pid.as_u32(),
            command: process
                .cmd()
                .iter()
                .map(|part| part.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
        })
        .collect()
}

/// Ends the process and all its descendants at once. A process that is gone already is no error.
///
/// Unix: the program was started in its own process group, so the group of `pid` is killed directly
/// (also after the group leader was reaped, ignoring `ESRCH`), and each descendant that the list
/// shows is killed too. Windows: `taskkill /T /F /PID` for `pid` and any remaining descendant whose
/// parent chain still names `pid`, run without a shell.
///
/// # Errors
/// The system refused to end a process, or `taskkill` could not run.
pub fn kill_tree(pid: u32) -> io::Result<()> {
    let system = snapshot(ProcessRefreshKind::nothing())?;
    let tree: Vec<u32> = descendants(&system, pid)
        .iter()
        .map(|member| member.as_u32())
        .collect();
    end(pid, &tree)
}

#[cfg(unix)]
fn end(pid: u32, tree: &[u32]) -> io::Result<()> {
    use rustix::io::Errno;
    use rustix::process::{Pid as Raw, Signal, kill_process, kill_process_group};

    let raw = |pid: u32| i32::try_from(pid).ok().and_then(Raw::from_raw);
    let mut outcome = Ok(());
    let mut note = |result: Result<(), Errno>| match result {
        Ok(()) | Err(Errno::SRCH) => {}
        Err(error) => outcome = Err(io::Error::from(error)),
    };
    if let Some(leader) = raw(pid) {
        note(kill_process_group(leader, Signal::KILL));
    }
    for member in tree.iter().filter_map(|member| raw(*member)) {
        note(kill_process(member, Signal::KILL));
    }
    outcome
}

#[cfg(windows)]
fn taskkill(pid: u32) -> io::Result<()> {
    let status = std::process::Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    // 128: the process was not found, so it is gone already.
    match status.code() {
        Some(0 | 128) => Ok(()),
        _ => Err(io::Error::other("taskkill failed")),
    }
}

#[cfg(windows)]
fn end(pid: u32, tree: &[u32]) -> io::Result<()> {
    taskkill(pid)?;
    for &member in tree {
        if member != pid {
            taskkill(member)?;
        }
    }
    Ok(())
}

/// The two things a watchdog does to a tree, so that a test can put a fake in their place.
pub trait Processes: Send + Sync {
    /// See [`tree_memory_mib`].
    fn tree_memory_mib(&self, pid: u32) -> Option<u64>;
    /// See [`kill_tree`].
    ///
    /// # Errors
    /// The system refused to end a process.
    fn kill_tree(&self, pid: u32) -> io::Result<()>;
}

/// The processes of this computer.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemProcesses;

impl Processes for SystemProcesses {
    fn tree_memory_mib(&self, pid: u32) -> Option<u64> {
        tree_memory_mib(pid)
    }
    fn kill_tree(&self, pid: u32) -> io::Result<()> {
        kill_tree(pid)
    }
}
