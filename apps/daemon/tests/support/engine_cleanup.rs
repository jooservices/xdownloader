use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

pub struct EngineCleanup {
    home: PathBuf,
}

impl EngineCleanup {
    pub fn new(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
        }
    }
}

impl Drop for EngineCleanup {
    fn drop(&mut self) {
        let pids = engines_for_home(&self.home);
        let Ok(mut system) = System::new() else {
            return;
        };
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::everything().without_tasks(),
        );
        for pid in pids {
            if let Some(engine) = system.process(Pid::from_u32(pid)) {
                engine.kill();
            }
        }
        while !engines_for_home(&self.home).is_empty() {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn engines_for_home(home: &Path) -> Vec<u32> {
    let Ok(mut system) = System::new() else {
        return Vec::new();
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::everything().without_tasks(),
    );
    let name = format!("xdownloader{}", std::env::consts::EXE_SUFFIX);
    system
        .processes()
        .iter()
        .filter(|(_, process)| {
            process.exe().and_then(Path::file_name) == Some(OsStr::new(&name))
                && process
                    .cmd()
                    .windows(2)
                    .any(|args| args[0] == OsStr::new("--home") && args[1] == home.as_os_str())
        })
        .map(|(pid, _)| pid.as_u32())
        .collect()
}
