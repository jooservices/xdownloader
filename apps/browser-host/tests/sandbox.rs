//! Snap and Flatpak: the host is registered where those browsers read, or the check says
//! `host.sandbox`. A pasted key is the extension's job (V70). This file stands in for that
//! extension and catches a ZIP on an engine that is already running.
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::process::{Command, Stdio};
use std::time::Duration;

use xd_browser_host::install::{Confined, Kind, Outcome, explain, judge, limit, manifest_dirs};
use xd_browser_host::place::show;

fn confined(kind: Kind, may_start: bool) -> Confined {
    Confined {
        browser: "firefox".into(),
        kind,
        may_start,
    }
}

fn missed() -> io::Error {
    io::Error::other("the engine did not answer")
}

fn unreadable() -> io::Error {
    io::Error::other("the answer had no status")
}

fn is_zip(link: &str) -> bool {
    link.to_ascii_lowercase().ends_with(".zip")
}

fn file_name(link: &str) -> &str {
    match link.rfind('/') {
        Some(cut) => &link[cut + 1..],
        None => link,
    }
}

/// The body of `POST /captures`. The page is the link: this way is used when only the file is known.
fn prepare(key: &str, link: &str) -> io::Result<String> {
    if key.is_empty() {
        return Err(io::Error::other("a key is required"));
    }
    if !is_zip(link) {
        return Err(io::Error::other("only a zip is caught this way"));
    }
    Ok(serde_json::json!({
        "link": link,
        "method": "GET",
        "page": link,
        "headers": [],
        "size": null,
        "name": file_name(link),
        "private": false
    })
    .to_string())
}

fn parse_status(text: &str) -> io::Result<u16> {
    match text.split_whitespace().nth(1) {
        Some(code) => code.parse().map_err(|_| unreadable()),
        None => Err(unreadable()),
    }
}

fn post(port: u16, key: &str, body: &str) -> io::Result<u16> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream =
        TcpStream::connect_timeout(&address, Duration::from_secs(3)).map_err(|_| missed())?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let head = format!(
        "POST /api/v1/captures HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {key}\r\nContent-Type: application/json\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n",
        len = body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.shutdown(Shutdown::Write)?;
    let mut buffer = String::new();
    stream.read_to_string(&mut buffer)?;
    parse_status(&buffer)
}

/// Catches one ZIP on an engine that is already listening. The engine is not started.
fn catch_zip(port: u16, key: &str, link: &str) -> io::Result<u16> {
    let body = prepare(key, link)?;
    let status = post(port, key, &body)?;
    if (200..300).contains(&status) {
        Ok(status)
    } else {
        Err(io::Error::other("the capture was refused"))
    }
}

fn the_capture(request: &str) {
    assert!(request.contains("Authorization: Bearer extension-key"));
    assert!(request.contains("POST /api/v1/captures "));
    assert!(request.contains("https://files.example/a.zip"));
    assert!(request.contains("\"method\":\"GET\""));
    assert!(request.contains("\"page\":\"https://files.example/a.zip\""));
    assert!(request.contains("\"headers\":[]"));
    assert!(request.contains("\"name\":\"a.zip\""));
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
        socket.read_to_string(&mut request).unwrap();
        let _ = sender.send(request);
        let body = "{}";
        let answer = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(answer.as_bytes()).unwrap();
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
    the_capture(&request);
    let (refused, _) = serve("403 Forbidden");
    let error = catch_zip(refused, "extension-key", "https://files.example/a.zip").unwrap_err();
    assert_eq!(error.to_string(), "the capture was refused");
}

#[test]
fn a_name_without_a_slash_is_the_whole_link() {
    assert_eq!(file_name("a.zip"), "a.zip");
    assert_eq!(file_name("https://files.example/a.zip"), "a.zip");
}

#[test]
fn a_key_and_a_zip_are_required_and_a_bad_answer_is_refused() {
    assert!(catch_zip(1, "", "a.zip").is_err());
    assert!(catch_zip(1, "k", "a.txt").is_err());
    let body = prepare("k", "A.ZIP").unwrap();
    assert!(body.contains("\"name\":\"A.ZIP\""));
    assert!(parse_status("").is_err());
    assert!(parse_status("HTTP/1.1").is_err());
    assert!(parse_status("HTTP/1.1 nope").is_err());
    assert_eq!(parse_status("HTTP/1.1 201 Created").unwrap(), 201);
}

#[test]
fn a_stopped_engine_is_not_started() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let error = catch_zip(port, "k", "a.zip").unwrap_err();
    assert_eq!(error.to_string(), "the engine did not answer");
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
