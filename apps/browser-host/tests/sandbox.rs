//! Snap and Flatpak: the host is registered where those browsers read, or the check says
//! `host.sandbox` and a pasted key catches a ZIP on an engine that is already running.
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

use xd_browser_host::install::{
    Confined, Kind, Outcome, catch_zip, explain, judge, limit, manifest_dirs,
};
use xd_browser_host::place::show;

fn confined(kind: Kind, may_start: bool) -> Confined {
    Confined {
        browser: "firefox".into(),
        kind,
        may_start,
    }
}

/// Answers one capture and keeps the request.
fn serve(status: &str) -> (u16, std::sync::mpsc::Receiver<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sender, receiver) = std::sync::mpsc::channel();
    let status = status.to_owned();
    std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = String::new();
        let _ = socket.read_to_string(&mut request);
        let _ = sender.send(request);
        let body = "{}";
        let answer = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(answer.as_bytes());
    });
    (port, receiver)
}

#[test]
fn test_ac1_snap_firefox_is_registered_or_the_check_offers_the_key() {
    let dirs = manifest_dirs(std::path::Path::new("/home/u"));
    let snap = dirs.iter().find(|(browser, folder)| {
        *browser == "firefox" && show(folder).contains("/snap/firefox/common/")
    });
    assert!(snap.is_some(), "Firefox from Snap has a folder it can read");
    let blocked = judge(&[confined(Kind::Snap, false)]);
    let Outcome::Limited(found) = blocked else {
        panic!("a snap that cannot start the host shows the limit");
    };
    let text = explain(&found);
    assert!(text.contains("host.sandbox"));
    assert!(text.contains("http://127.0.0.1:17480"));
    assert!(text.contains("Bearer"));
    assert!(text.contains("extension"));
    assert!(!found.starts_engine);
    assert_eq!(judge(&[confined(Kind::Snap, true)]), Outcome::Connected);
    assert_eq!(limit().code, "host.sandbox");
}

#[test]
fn test_ac2_a_flatpak_without_the_right_offers_the_key_and_a_pasted_key_catches_a_zip() {
    let blocked = judge(&[confined(Kind::Flatpak, false)]);
    let Outcome::Limited(found) = blocked else {
        panic!("flatpak without the right to talk to the host");
    };
    let text = explain(&found);
    assert!(text.contains("host.sandbox"), "{text}");
    assert!(text.contains("paste it"), "{text}");
    assert!(!found.starts_engine);
    let (port, requests) = serve("201 Created");
    let status = catch_zip(port, "extension-key", "https://files.example/a.zip").unwrap();
    assert_eq!(status, 201);
    let request = requests.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(request.contains("Authorization: Bearer extension-key"));
    assert!(request.contains("POST /api/v1/captures "));
    assert!(request.contains("https://files.example/a.zip"));
    assert!(request.contains("\"name\":\"a.zip\""));
    let (refused, _) = serve("403 Forbidden");
    let error = catch_zip(refused, "extension-key", "https://files.example/a.zip").unwrap_err();
    assert_eq!(error.to_string(), "the capture was refused");
}

#[test]
fn sandbox_on_the_program_prints_ok_or_the_limit() {
    let run = |arg: &str| {
        Command::new(env!("CARGO_BIN_EXE_xdownloader-host"))
            .args(["sandbox", arg])
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let allowed = run("--allow");
    assert!(allowed.status.success());
    assert_eq!(String::from_utf8(allowed.stdout).unwrap().trim(), "ok");
    let forbidden = run("--forbid");
    assert!(!forbidden.status.success());
    let text = String::from_utf8(forbidden.stdout).unwrap();
    assert!(text.contains("host.sandbox"));
    assert!(text.contains("the engine cannot be started this way"));
    assert!(!text.contains('\\'));
    let missing = run("--no");
    assert!(!missing.status.success());
}
