//! ClamAV: `clamdscan` when its daemon answers, else `clamscan`.
use crate::{
    Finding,
    probe::{Attempt, attempt, clean_or_broken, finish, found},
    run::{Output, Runner},
};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
use xd_core::{control::Stop, step::StepError};

/// The search path first; the folders where Homebrew and many packages put it are tried too, because a program started from a browser has a short path.
pub(crate) fn programs(name: &str) -> Vec<PathBuf> {
    ["", "/opt/homebrew/bin", "/usr/local/bin"]
        .into_iter()
        .map(|dir| Path::new(dir).join(name))
        .collect()
}

/// A full path, so a name that starts with `-` is never read as an option.
fn full(file: &Path) -> OsString {
    std::path::absolute(file)
        .unwrap_or_else(|_| file.to_path_buf())
        .into_os_string()
}

/// `--fdpass` lets the daemon read a file it has no right to open itself.
pub(crate) fn daemon_args(file: &Path) -> Vec<OsString> {
    vec!["--fdpass".into(), "--no-summary".into(), full(file)]
}

pub(crate) fn alone_args(file: &Path) -> Vec<OsString> {
    vec!["--no-summary".into(), full(file)]
}

/// Exit code 1 is a virus, 0 is clean, 2 is an error. The name is in the line `path: Name FOUND`.
fn judge(output: &Output) -> Attempt {
    if output.code != Some(1) {
        return clean_or_broken(output);
    }
    found(output.stdout.lines().find_map(|line| {
        let (_, name) = line.trim_end().strip_suffix(" FOUND")?.rsplit_once(": ")?;
        Some(name.to_string())
    }))
}

/// The scanner that answered wins. A scanner that exists but failed is an error, only when nothing exists is there no scanner.
fn combine(daemon: Attempt, alone: Attempt) -> Attempt {
    match (daemon, alone) {
        (_, done @ Attempt::Done(_)) | (done @ Attempt::Done(_), _) => done,
        (Attempt::Broken, _) | (_, Attempt::Broken) => Attempt::Broken,
        _ => Attempt::Missing,
    }
}

pub(crate) async fn scan(
    runner: &dyn Runner,
    file: &Path,
    stop: Stop,
) -> Result<Finding, StepError> {
    let daemon = attempt(
        runner,
        &programs("clamdscan"),
        &daemon_args(file),
        &stop,
        judge,
    )
    .await?;
    if let Attempt::Done(finding) = daemon {
        return Ok(finding);
    }
    let alone = attempt(
        runner,
        &programs("clamscan"),
        &alone_args(file),
        &stop,
        judge,
    )
    .await?;
    finish(combine(daemon, alone))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::RunError;
    use crate::testing::{FakeRunner, idle, said};

    const MISSING: Result<Output, RunError> = Err(RunError::Missing);

    async fn run(runner: &FakeRunner) -> Result<Finding, StepError> {
        let (_tx, stop) = idle();
        scan(runner, Path::new("/data/file.bin"), stop).await
    }

    #[test]
    fn programs_are_tried_in_the_search_path_and_in_known_folders() {
        assert_eq!(
            programs("clamscan"),
            [
                PathBuf::from("clamscan"),
                Path::new("/opt/homebrew/bin").join("clamscan"),
                Path::new("/usr/local/bin").join("clamscan"),
            ]
        );
    }

    #[test]
    fn the_file_is_always_a_full_path() {
        let relative = full(Path::new("-rf"));
        assert!(Path::new(&relative).is_absolute());
        assert_eq!(full(Path::new("")), OsString::from(""));
    }

    #[test]
    fn the_arguments_never_remove_the_file() {
        let daemon = daemon_args(Path::new("/data/file.bin"));
        assert_eq!(
            daemon[..2],
            ["--fdpass", "--no-summary"].map(OsString::from)
        );
        let alone = alone_args(Path::new("/data/file.bin"));
        assert_eq!(alone[0], OsString::from("--no-summary"));
        assert_eq!(alone.len(), 2);
    }

    #[tokio::test]
    async fn the_daemon_finds_a_virus_and_says_its_name() {
        let runner = FakeRunner::new(&[(
            "clamdscan",
            said("/data/file.bin: Eicar-Signature FOUND\n", 1),
        )]);
        assert_eq!(
            run(&runner).await,
            Ok(Finding::Infected {
                name: "Eicar-Signature".into()
            })
        );
        assert_eq!(runner.calls(), ["clamdscan"]);
    }

    #[tokio::test]
    async fn a_name_is_found_also_when_the_path_has_a_colon() {
        let runner = FakeRunner::new(&[(
            "clamdscan",
            said("/a: b/file: Win.Test.EICAR_HDB-1 FOUND", 1),
        )]);
        assert_eq!(
            run(&runner).await,
            Ok(Finding::Infected {
                name: "Win.Test.EICAR_HDB-1".into()
            })
        );
    }

    #[tokio::test]
    async fn a_virus_without_a_readable_line_is_called_unknown() {
        let runner = FakeRunner::new(&[("clamdscan", said("???", 1))]);
        assert_eq!(
            run(&runner).await,
            Ok(Finding::Infected {
                name: "unknown".into()
            })
        );
    }

    #[tokio::test]
    async fn a_found_line_without_a_path_is_called_unknown() {
        let runner = FakeRunner::new(&[("clamdscan", said("Eicar FOUND", 1))]);
        assert_eq!(
            run(&runner).await,
            Ok(Finding::Infected {
                name: "unknown".into()
            })
        );
    }

    #[tokio::test]
    async fn a_timeout_of_clamscan_ends_the_search() {
        let runner =
            FakeRunner::new(&[("clamdscan", MISSING), ("clamscan", Err(RunError::Timeout))]);
        assert_eq!(run(&runner).await.unwrap_err().failure.code, "scan.timeout");
    }

    #[tokio::test]
    async fn a_clean_answer_of_the_daemon_ends_the_search() {
        let runner = FakeRunner::new(&[("clamdscan", said("/data/file.bin: OK", 0))]);
        assert_eq!(run(&runner).await, Ok(Finding::Clean));
        assert_eq!(runner.calls(), ["clamdscan"]);
    }

    #[tokio::test]
    async fn clamscan_is_used_when_the_daemon_is_not_installed() {
        let runner = FakeRunner::new(&[("clamdscan", MISSING), ("clamscan", said("", 0))]);
        assert_eq!(run(&runner).await, Ok(Finding::Clean));
    }

    #[tokio::test]
    async fn clamscan_is_used_when_the_daemon_does_not_answer() {
        let runner = FakeRunner::new(&[
            ("clamdscan", said("Could not connect to clamd", 2)),
            ("clamscan", said("/data/file.bin: Eicar-Signature FOUND", 1)),
        ]);
        assert_eq!(
            run(&runner).await,
            Ok(Finding::Infected {
                name: "Eicar-Signature".into()
            })
        );
    }

    #[tokio::test]
    async fn a_daemon_that_fails_without_clamscan_is_an_error_never_clean() {
        let runner = FakeRunner::new(&[("clamdscan", said("", 2)), ("clamscan", MISSING)]);
        assert_eq!(run(&runner).await.unwrap_err().failure.code, "scan.failed");
    }

    #[tokio::test]
    async fn a_clamscan_that_fails_is_an_error() {
        let runner = FakeRunner::new(&[("clamdscan", MISSING), ("clamscan", said("", 2))]);
        assert_eq!(run(&runner).await.unwrap_err().failure.code, "scan.failed");
    }

    #[tokio::test]
    async fn a_program_that_cannot_start_is_an_error() {
        let runner = FakeRunner::new(&[("clamdscan", Err(RunError::Failed))]);
        assert_eq!(run(&runner).await.unwrap_err().failure.code, "scan.failed");
    }

    #[tokio::test]
    async fn no_program_at_all_is_no_scanner() {
        let runner = FakeRunner::new(&[("clamdscan", MISSING), ("clamscan", MISSING)]);
        assert_eq!(run(&runner).await, Ok(Finding::NoScanner));
    }

    #[tokio::test]
    async fn a_timeout_ends_the_search_without_a_second_try() {
        let runner = FakeRunner::new(&[("clamdscan", Err(RunError::Timeout))]);
        let err = run(&runner).await.unwrap_err();
        assert_eq!(
            (err.failure.code.as_str(), err.retryable),
            ("scan.timeout", false)
        );
        assert_eq!(runner.calls(), ["clamdscan"]);
    }

    #[tokio::test]
    async fn a_stop_ends_the_search() {
        let runner = FakeRunner::new(&[("clamdscan", Err(RunError::Stopped))]);
        let err = run(&runner).await.unwrap_err();
        assert_eq!(
            (err.failure.code.as_str(), err.retryable),
            ("scan.stopped", true)
        );
    }
}
