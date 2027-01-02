//! Stands in for `yt-dlp` in tests of `xd-feature-media`. Works identically on Unix and Windows.
//!
//! Reads instructions from `<own path>.cfg` and records every invocation's arguments as one line
//! in `<own path>.calls`, separated by `\t`. Uses only `std` so the binary stays small.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

fn sidecar(suffix: &str) -> OsString {
    let mut path = std::env::current_exe().expect("own path").into_os_string();
    path.push(suffix);
    path
}

fn record_call() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(sidecar(".calls"))
        .expect("open calls log");
    writeln!(file, "{}", args.join("\t")).expect("write calls log");
}

fn main() -> ExitCode {
    record_call();
    let cfg = std::fs::read_to_string(sidecar(".cfg")).unwrap_or_default();
    let cmd = cfg.trim();
    if let Some(path) = cmd.strip_prefix("ok:") {
        let data = std::fs::read(path.trim()).expect("read fixture");
        let _ = std::io::stdout().write_all(&data);
        return ExitCode::SUCCESS;
    }
    if let Some(raw) = cmd.strip_prefix("json:") {
        let _ = std::io::stdout().write_all(raw.as_bytes());
        return ExitCode::SUCCESS;
    }
    if let Some(code_str) = cmd.strip_prefix("fail:") {
        let code: u8 = code_str.trim().parse().unwrap_or(1);
        let _ = writeln!(
            std::io::stderr(),
            "ERROR: extractor failed for https://secret.example/watch?token=abc"
        );
        return ExitCode::from(code);
    }
    if let Some(ms_str) = cmd.strip_prefix("sleep:") {
        let ms: u64 = ms_str.trim().parse().unwrap_or(5_000);
        thread::sleep(Duration::from_millis(ms));
        return ExitCode::SUCCESS;
    }
    if let Some(len_str) = cmd.strip_prefix("flood:") {
        let mut remaining: usize = len_str.trim().parse().unwrap_or(0);
        let chunk = [b'a'; 8192];
        let mut out = std::io::stdout();
        while remaining > 0 {
            let take = remaining.min(chunk.len());
            if out.write_all(&chunk[..take]).is_err() {
                break;
            }
            remaining -= take;
        }
        return ExitCode::SUCCESS;
    }
    if cmd == "bad-utf8" {
        let _ = std::io::stdout().write_all(&[0xff, 0xfe, 0xfd]);
        return ExitCode::SUCCESS;
    }
    ExitCode::from(1)
}
