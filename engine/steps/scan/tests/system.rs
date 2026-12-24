//! The two scanners of the computer, started for real. What they answer depends on the machine,
//! so a harmless file may be clean or without a scanner, but it is never reported as infected.
use std::path::PathBuf;
use tokio::sync::watch;
use xd_core::control::Stop;
use xd_step_scan::{ClamAv, Defender, Finding, Scanner};

async fn harmless(scanner: &dyn Scanner) {
    let dir = std::env::temp_dir().join("xd-step-scan-system-test");
    std::fs::create_dir_all(&dir).unwrap();
    let file: PathBuf = dir.join("harmless.txt");
    std::fs::write(&file, "nothing to see\n").unwrap();
    let (_tx, rx) = watch::channel(false);
    let out = scanner.scan(&file, Stop(rx)).await;
    assert!(!matches!(out, Ok(Finding::Infected { .. })));
    assert!(file.exists(), "a scanner of ours never deletes the file");
}

#[tokio::test]
async fn defender_does_not_find_a_virus_in_a_harmless_file() {
    harmless(&Defender).await;
}

#[tokio::test]
async fn clamav_does_not_find_a_virus_in_a_harmless_file() {
    harmless(&ClamAv).await;
}
