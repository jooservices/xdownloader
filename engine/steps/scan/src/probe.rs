//! What both scanners share: try the programs one by one and turn the answer into a finding.
use crate::{
    Finding,
    run::{Output, RunError, Runner},
};
use std::{ffi::OsString, path::PathBuf};
use xd_core::{
    control::{Failure, Stop},
    step::StepError,
};

/// What came of trying one scanner.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Attempt {
    /// None of its programs exists.
    Missing,
    /// It exists but gave no usable answer.
    Broken,
    /// It answered.
    Done(Finding),
}

fn error(code: &str, retryable: bool) -> StepError {
    StepError {
        failure: Failure::new(code),
        retryable,
    }
}

/// The scanner exists but did not answer: the file is not clean.
pub(crate) fn failed() -> StepError {
    error("scan.failed", true)
}

/// The file has a virus; only its name goes to the user, never a path.
pub(crate) fn infected(name: &str) -> StepError {
    StepError {
        failure: Failure::new("scan.infected").with("name", name),
        retryable: false,
    }
}

/// Tries each program until one exists. A timeout or a stop ends everything.
pub(crate) async fn attempt(
    runner: &dyn Runner,
    programs: &[PathBuf],
    args: &[OsString],
    stop: &Stop,
    judge: fn(&Output) -> Attempt,
) -> Result<Attempt, StepError> {
    for program in programs {
        match runner.run(program, args, stop.clone()).await {
            Ok(output) => return Ok(judge(&output)),
            Err(RunError::Missing) => {}
            Err(RunError::Failed) => return Ok(Attempt::Broken),
            Err(RunError::Timeout) => return Err(error("scan.timeout", false)),
            Err(RunError::Stopped) => return Err(error("scan.stopped", true)),
        }
    }
    Ok(Attempt::Missing)
}

/// Exit code 0 is clean; anything else without a finding is no answer.
pub(crate) fn clean_or_broken(output: &Output) -> Attempt {
    if output.code == Some(0) {
        Attempt::Done(Finding::Clean)
    } else {
        Attempt::Broken
    }
}

/// A missing scanner is a finding of its own; a broken one is an error, never "clean".
pub(crate) fn finish(attempt: Attempt) -> Result<Finding, StepError> {
    match attempt {
        Attempt::Missing => Ok(Finding::NoScanner),
        Attempt::Broken => Err(failed()),
        Attempt::Done(finding) => Ok(finding),
    }
}

/// The name of the virus, or a word for "the scanner did not say".
pub(crate) fn found(name: Option<String>) -> Attempt {
    Attempt::Done(Finding::Infected {
        name: name.unwrap_or_else(|| "unknown".into()),
    })
}
