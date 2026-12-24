//! Microsoft Defender, started with `MpCmdRun.exe -Scan -ScanType 3`.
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

/// Where the program may be: the folder of Windows, then the search path.
pub(crate) fn programs(program_files: Option<OsString>) -> Vec<PathBuf> {
    let mut list: Vec<PathBuf> = program_files
        .map(|dir| {
            Path::new(&dir)
                .join("Windows Defender")
                .join("MpCmdRun.exe")
        })
        .into_iter()
        .collect();
    list.push(PathBuf::from("MpCmdRun.exe"));
    list
}

/// Custom scan of one file. Remediation is off: the file is never deleted or moved by us.
pub(crate) fn args(file: &Path) -> Vec<OsString> {
    let mut list: Vec<OsString> = ["-Scan", "-ScanType", "3", "-DisableRemediation", "-File"]
        .into_iter()
        .map(OsString::from)
        .collect();
    list.push(file.as_os_str().to_owned());
    list
}

/// A line `Threat : name` is a finding, whatever the exit code says. Without it only exit code 0 is clean.
fn judge(output: &Output) -> Attempt {
    let threat = output
        .stdout
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.trim() == "Threat")
        .map(|(_, name)| name.trim().to_string());
    match threat {
        Some(name) => found(Some(name)),
        None => clean_or_broken(output),
    }
}

pub(crate) async fn scan(
    runner: &dyn Runner,
    programs: &[PathBuf],
    file: &Path,
    stop: Stop,
) -> Result<Finding, StepError> {
    finish(attempt(runner, programs, &args(file), &stop, judge).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::RunError;
    use crate::testing::{FakeRunner, idle, said};

    fn path(text: &str) -> PathBuf {
        PathBuf::from(text)
    }

    #[test]
    fn the_program_is_looked_for_in_the_folder_of_windows_and_then_everywhere() {
        let list = programs(Some("C:/Program Files".into()));
        assert_eq!(
            list,
            [
                Path::new("C:/Program Files")
                    .join("Windows Defender")
                    .join("MpCmdRun.exe"),
                path("MpCmdRun.exe")
            ]
        );
        assert_eq!(programs(None), [path("MpCmdRun.exe")]);
    }

    #[test]
    fn the_arguments_are_a_custom_scan_without_remediation() {
        let list = args(Path::new("a b/file.zip"));
        let words: Vec<_> = list.iter().map(|a| a.to_string_lossy()).collect();
        assert_eq!(
            words,
            [
                "-Scan",
                "-ScanType",
                "3",
                "-DisableRemediation",
                "-File",
                "a b/file.zip"
            ]
        );
    }

    #[tokio::test]
    async fn a_threat_line_is_an_infection_with_its_name() {
        let text = "Scan starting...\nScan finished.\nScanning x found 1 threats.\n----\nThreat                  : Virus:DOS/EICAR_Test_File\nResources               : 1 total\n";
        let runner = FakeRunner::new(&[("MpCmdRun.exe", said(text, 2))]);
        let (_tx, stop) = idle();
        let out = scan(&runner, &[path("MpCmdRun.exe")], Path::new("x"), stop).await;
        assert_eq!(
            out,
            Ok(Finding::Infected {
                name: "Virus:DOS/EICAR_Test_File".into()
            })
        );
    }

    #[tokio::test]
    async fn exit_code_zero_without_a_threat_is_clean() {
        let runner =
            FakeRunner::new(&[("MpCmdRun.exe", said("Scan finished. found no threats.", 0))]);
        let (_tx, stop) = idle();
        let out = scan(&runner, &[path("MpCmdRun.exe")], Path::new("x"), stop).await;
        assert_eq!(out, Ok(Finding::Clean));
    }

    #[tokio::test]
    async fn another_exit_code_without_a_threat_is_an_error_never_clean() {
        let runner = FakeRunner::new(&[("MpCmdRun.exe", said("something went wrong", 2))]);
        let (_tx, stop) = idle();
        let out = scan(&runner, &[path("MpCmdRun.exe")], Path::new("x"), stop).await;
        assert_eq!(out.unwrap_err().failure.code, "scan.failed");
    }

    #[tokio::test]
    async fn the_next_program_is_tried_when_the_first_is_missing() {
        let runner = FakeRunner::new(&[
            ("first.exe", Err(RunError::Missing)),
            ("second.exe", said("", 0)),
        ]);
        let (_tx, stop) = idle();
        let list = [path("first.exe"), path("second.exe")];
        let out = scan(&runner, &list, Path::new("x"), stop).await;
        assert_eq!(out, Ok(Finding::Clean));
    }

    #[tokio::test]
    async fn a_timeout_is_an_error_of_its_own() {
        let runner = FakeRunner::new(&[("MpCmdRun.exe", Err(RunError::Timeout))]);
        let (_tx, stop) = idle();
        let out = scan(&runner, &[path("MpCmdRun.exe")], Path::new("x"), stop).await;
        assert_eq!(out.unwrap_err().failure.code, "scan.timeout");
    }

    #[tokio::test]
    async fn no_program_at_all_is_no_scanner() {
        let runner = FakeRunner::new(&[("MpCmdRun.exe", Err(RunError::Missing))]);
        let (_tx, stop) = idle();
        let out = scan(&runner, &[path("MpCmdRun.exe")], Path::new("x"), stop).await;
        assert_eq!(out, Ok(Finding::NoScanner));
    }
}
