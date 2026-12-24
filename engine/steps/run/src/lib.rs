//! Step `run`: starts a program of the user with each finished file.
//!
//! The name of a file comes from strangers, so no shell ever reads it: the program is started
//! directly with a list of arguments, the file is one of them and always data. The program has an
//! absolute path and a time limit; at the limit the program and everything it started is stopped.
#![deny(missing_docs)]

use async_trait::async_trait;
use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use serde::Deserialize;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use xd_core::control::{Failure, Stop};
use xd_core::step::{Step, StepContext, StepError};

/// What the user chose for this step.
#[derive(Clone, Debug, Deserialize)]
pub struct RunOptions {
    /// Absolute path of the program. A `.bat` or `.cmd` file is refused: Windows runs it through a shell.
    pub program: PathBuf,
    /// Arguments; `{file}` becomes the finished file, as one argument.
    #[serde(default)]
    pub args: Vec<String>,
    /// Limit in seconds, at least 1. Only an admin can set it; the default is 600.
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u32,
}

fn default_timeout_secs() -> u32 {
    600
}

const PLACEHOLDER: &str = "{file}";

const SCHEMA: &str = r#"{
  "type": "object",
  "required": ["program"],
  "properties": {
    "program": { "type": "string", "description": "Absolute path of the program; .bat and .cmd are refused" },
    "args": { "type": "array", "items": { "type": "string" }, "default": [] },
    "timeout_secs": { "type": "integer", "minimum": 1, "default": 600 }
  },
  "additionalProperties": false
}"#;

/// The arguments for one file: `{file}` is replaced by the path, and the path stays inside its one argument.
pub fn arguments(args: &[String], file: &Path) -> Vec<OsString> {
    args.iter().map(|arg| substitute(arg, file)).collect()
}

fn substitute(arg: &str, file: &Path) -> OsString {
    let mut parts = arg.split(PLACEHOLDER);
    let mut out = OsString::from(parts.next().unwrap_or_default());
    for part in parts {
        out.push(file);
        out.push(part);
    }
    out
}

impl RunOptions {
    /// The reason this choice may not start, if any.
    fn refusal(&self) -> Option<&'static str> {
        if !self.program.is_absolute() {
            Some("relative")
        } else if is_shell_script(&self.program) {
            Some("shell_script")
        } else if self.timeout_secs == 0 {
            Some("timeout")
        } else {
            None
        }
    }
}

/// Windows ignores dots and spaces at the end of a name, so `run.bat.` is a script too.
fn is_shell_script(program: &Path) -> bool {
    let name = program
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let name = name.trim_end_matches(['.', ' ']);
    name.ends_with(".bat") || name.ends_with(".cmd")
}

fn not_started(reason: &str) -> StepError {
    StepError {
        failure: Failure::new("run.not_started").with("reason", reason),
        retryable: false,
    }
}

fn exit_code(code: i32) -> StepError {
    StepError {
        failure: Failure::new("run.exit_code").with("code", code),
        retryable: false,
    }
}

fn timed_out(seconds: u32) -> StepError {
    StepError {
        failure: Failure::new("run.timeout").with("seconds", seconds),
        retryable: false,
    }
}

fn stopped() -> StepError {
    StepError {
        failure: Failure::new("run.stopped"),
        retryable: true,
    }
}

fn read_options(options: &serde_json::Value) -> Result<RunOptions, StepError> {
    let options: RunOptions =
        serde_json::from_value(options.clone()).map_err(|_| not_started("options"))?;
    match options.refusal() {
        Some(reason) => Err(not_started(reason)),
        None => Ok(options),
    }
}

/// Puts the program and everything it starts in a process group, so one signal reaches all of them.
#[cfg(unix)]
fn contain(command: &mut CommandWrap) {
    command.wrap(process_wrap::tokio::ProcessGroup::leader());
}

/// Puts the program and everything it starts in a Job Object, so one call ends all of them.
#[cfg(windows)]
fn contain(command: &mut CommandWrap) {
    command.wrap(process_wrap::tokio::JobObject);
}

fn spawn(options: &RunOptions, file: &Path) -> Result<Box<dyn ChildWrapper>, StepError> {
    let mut command = std::process::Command::new(&options.program);
    command
        .args(arguments(&options.args, file))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut command = CommandWrap::from(tokio::process::Command::from(command));
    contain(&mut command);
    command.wrap(KillOnDrop);
    command.spawn().map_err(|_| not_started("spawn"))
}

/// How the program ended.
enum Ending {
    /// By itself, with this code; `-1` when there is none (a signal, or the wait failed).
    Exited(i32),
    /// The limit passed.
    TimedOut,
    /// The engine asked to end.
    Stopped,
}

async fn wait(child: &mut dyn ChildWrapper, limit: Duration, stop: &mut Stop) -> Ending {
    tokio::select! {
        waited = tokio::time::timeout(limit, child.wait()) => match waited {
            Ok(status) => Ending::Exited(status.ok().and_then(|s| s.code()).unwrap_or(-1)),
            Err(_) => Ending::TimedOut,
        },
        () = stop.wait() => Ending::Stopped,
    }
}

async fn run_file(options: &RunOptions, file: &Path, stop: &mut Stop) -> Result<(), StepError> {
    let mut child = spawn(options, file)?;
    let limit = Duration::from_secs(u64::from(options.timeout_secs));
    let ending = wait(child.as_mut(), limit, stop).await;
    if let Ending::Exited(code) = ending {
        return if code == 0 {
            Ok(())
        } else {
            Err(exit_code(code))
        };
    }
    // The tree is still alive: end it all and collect it, so nothing is left behind.
    let _ = Box::into_pin(child.kill()).await;
    Err(match ending {
        Ending::Stopped => stopped(),
        _ => timed_out(options.timeout_secs),
    })
}

/// Runs a program of the user with each finished file.
///
/// Failures: `run.not_started` (`reason`), `run.exit_code` (`code`), `run.timeout` (`seconds`) and
/// `run.stopped` when the engine ends while the program runs.
pub struct Run;

#[async_trait]
impl Step for Run {
    fn id(&self) -> &str {
        "run"
    }

    fn options_schema(&self) -> &'static str {
        SCHEMA
    }

    async fn run(
        &self,
        files: Vec<PathBuf>,
        options: &serde_json::Value,
        mut cx: StepContext<'_>,
    ) -> Result<Vec<PathBuf>, StepError> {
        let options = read_options(options)?;
        for file in &files {
            run_file(&options, file, &mut cx.stop).await?;
        }
        Ok(files)
    }
}
