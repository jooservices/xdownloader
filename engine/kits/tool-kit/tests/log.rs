use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use tracing_subscriber::layer::SubscriberExt;
use xd_test_kit::assert_absent;
use xd_tool_kit::log::{self, HideWriter};

#[derive(Debug)]
struct Request {
    url: String,
    cookie: String,
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("xd-tool-kit-{}-{name}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).expect("create folder");
    dir
}

fn log_to(file: &std::path::Path, run: impl FnOnce()) {
    let out = Mutex::new(fs::File::create(file).expect("create log"));
    let subscriber = tracing_subscriber::registry().with(log::layer(out));
    tracing::subscriber::with_default(subscriber, run);
}

#[test]
fn test_log_file_never_holds_the_cookie_or_the_token_ac2() {
    let dir = folder("ac2");
    let file = dir.join("engine.log");
    log_to(&file, || {
        let q = Request {
            url: "https://a.com/x/report.pdf?token=MARK2".to_owned(),
            cookie: "MARK1".to_owned(),
        };
        tracing::info!(request = ?q);
        assert!(!q.url.is_empty() && !q.cookie.is_empty());
    });
    assert_absent(&["MARK1", "MARK2"], &dir);
    let written = fs::read_to_string(&file).expect("read log");
    assert!(written.contains("https://a.com/….pdf"), "{written}");
    assert!(written.contains("INFO"), "{written}");
    fs::remove_dir_all(&dir).ok();
}

fn warn_with_secrets() {
    tracing::warn!(
        cookie = "MARK1",
        link = "https://a.com/p?q=MARK2",
        code = "disk.full",
        "Bearer MARK3 refused for https://h.org/f.bin?k=MARK4"
    );
}

#[test]
fn test_log_hides_message_and_every_field() {
    let dir = folder("fields");
    let file = dir.join("engine.log");
    log_to(&file, || {
        warn_with_secrets();
        tracing::error!("disk full, 5 bytes missing");
    });
    assert_absent(&["MARK1", "MARK2", "MARK3", "MARK4"], &dir);
    let written = fs::read_to_string(&file).expect("read log");
    assert!(written.contains("code=\"disk.full\""), "{written}");
    assert!(written.contains("disk full, 5 bytes missing"), "{written}");
    assert_eq!(written.lines().count(), 2, "{written}");
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_writer_hides_a_secret_that_arrives_in_two_writes() {
    let mut out = Vec::new();
    {
        let mut writer = HideWriter::new(&mut out);
        writer.write_all(b"Cookie: MAR").expect("write");
        writer.write_all(b"K1; x=2\n").expect("write");
    }
    assert_eq!(String::from_utf8(out).expect("utf8"), "Cookie: …\n");
}

#[test]
fn test_writer_flush_emits_once_and_drop_adds_nothing() {
    let mut out = Vec::new();
    {
        let mut writer = HideWriter::new(&mut out);
        writer.write_all(b"Bearer MARK1").expect("write");
        writer.flush().expect("flush");
        writer.flush().expect("flush again");
    }
    assert_eq!(String::from_utf8(out).expect("utf8"), "Bearer …");
}

#[test]
fn test_writer_reports_all_bytes_and_accepts_bytes_that_are_not_text() {
    let mut out = Vec::new();
    {
        let mut writer = HideWriter::new(&mut out);
        assert_eq!(writer.write(&[0x66, 0xff, 0x67]).expect("write"), 3);
    }
    assert_eq!(String::from_utf8(out).expect("utf8"), "f\u{fffd}g");
}

struct Broken;

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("broken"))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::other("broken"))
    }
}

#[test]
fn test_writer_does_not_panic_when_the_target_is_broken() {
    let mut writer = HideWriter::new(Broken);
    writer.write_all(b"x").expect("buffered");
    drop(writer);
}
