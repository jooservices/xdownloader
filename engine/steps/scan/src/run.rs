//! Starting a program of the computer: directly, never through a shell, with a time limit.
use async_trait::async_trait;
use std::{ffi::OsString, io, path::Path, process::Stdio, time::Duration};
use tokio::process::Command;
use xd_core::control::Stop;

/// The longest time a scan may take.
pub const LONGEST: Duration = Duration::from_secs(10 * 60);

/// What a program said and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// Exit code; `None` when the system ended the program with a signal.
    pub code: Option<i32>,
    /// What it printed.
    pub stdout: String,
}

/// Why a program gave no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunError {
    /// There is no such program.
    Missing,
    /// The system could not start it or read its answer.
    Failed,
    /// It did not end within the limit and was killed.
    Timeout,
    /// The engine asked to stop, so it was killed.
    Stopped,
}
impl From<io::Error> for RunError {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::NotFound {
            Self::Missing
        } else {
            Self::Failed
        }
    }
}

/// Starts programs. A test uses a fake, so no scanner has to be installed.
#[async_trait]
pub trait Runner: Send + Sync {
    /// Runs `program` with `args` and waits for its end, a stop or the limit.
    async fn run(&self, program: &Path, args: &[OsString], stop: Stop) -> Result<Output, RunError>;
}

/// Starts the real program. The program is killed when it takes too long, when a stop comes, or when the caller drops the future.
pub struct SystemRunner {
    limit: Duration,
}
impl SystemRunner {
    /// A runner that ends a program after `limit`.
    pub fn new(limit: Duration) -> Self {
        Self { limit }
    }
}
impl Default for SystemRunner {
    fn default() -> Self {
        Self::new(LONGEST)
    }
}
fn output(done: std::process::Output) -> Output {
    Output {
        code: done.status.code(),
        stdout: String::from_utf8_lossy(&done.stdout).into_owned(),
    }
}
#[async_trait]
impl Runner for SystemRunner {
    async fn run(
        &self,
        program: &Path,
        args: &[OsString],
        mut stop: Stop,
    ) -> Result<Output, RunError> {
        let child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        tokio::select! {
            done = child.wait_with_output() => Ok(output(done?)),
            () = tokio::time::sleep(self.limit) => Err(RunError::Timeout),
            () = stop.wait() => Err(RunError::Stopped),
        }
    }
}
