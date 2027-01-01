//! Integration and unit tests for clipboard watching (`XDWL-295`).
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tempfile::TempDir;
use tokio::sync::{broadcast, watch};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use xd_core::control::{Event, Events, Stop};
use xd_feature_capture::app::clipboard::{
    CLIPBOARD_EVENT, Clipboard, POLL_INTERVAL, clipboard_event, offer, watch as watch_clipboard,
};
use xd_feature_capture::app::policy::{PolicyPatch, update as update_policy};
use xd_feature_capture::domain::policy::{CaptureRule, POLICY_CHANGED_EVENT, Policy};
use xd_platform_os::fake::FakeClipboard;
use xd_store_kit::Pool;

struct Harness {
    dir: TempDir,
    pool: Pool,
    events: Events,
}

async fn harness() -> Harness {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db"))
        .await
        .expect("open db");
    xd_store_kit::prepare(&pool).await.expect("prepare store");
    xd_feature_capture::prepare(&pool)
        .await
        .expect("prepare capture");
    let (tx, _) = broadcast::channel(4);
    Harness {
        dir,
        pool,
        events: Events(tx),
    }
}

async fn enable_clipboard(env: &Harness, revision: u64, enabled: bool) {
    let patch = PolicyPatch {
        clipboard: Some(enabled),
        ..PolicyPatch::default()
    };
    update_policy(&env.pool, &env.events, revision, patch)
        .await
        .expect("update capture policy");
}

async fn outbox_clipboard_events(pool: &Pool) -> Vec<Event> {
    xd_store_kit::stored_events(pool)
        .await
        .expect("read outbox")
        .into_iter()
        .map(|stored| stored.event)
        .filter(|event| matches!(event, Event::Module { name, .. } if name == CLIPBOARD_EVENT))
        .collect()
}

async fn wait_for_reads(clip: &FakeClipboard, target: usize) {
    for attempt in 0..500 {
        if clip.reads() >= target {
            return;
        }
        tokio::task::yield_now().await;
        if attempt >= 10 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    panic!(
        "expected at least {target} clipboard reads, got {}",
        clip.reads()
    );
}

async fn tick_once(clip: &FakeClipboard) {
    let before = clip.reads();
    tokio::time::advance(POLL_INTERVAL).await;
    wait_for_reads(clip, before + 1).await;
}

async fn next_clipboard_event(rx: &mut broadcast::Receiver<Event>) -> Event {
    loop {
        match rx.recv().await {
            Ok(event) if matches!(&event, Event::Module { name, .. } if name == CLIPBOARD_EVENT) => {
                return event;
            }
            Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => panic!("event channel closed"),
        }
    }
}

fn scan_dir_for_bytes(root: &Path, needle: &[u8]) -> (usize, bool) {
    let mut files = 0usize;
    let mut found = false;
    let Ok(entries) = fs::read_dir(root) else {
        return (0, false);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let (sub_files, sub_found) = scan_dir_for_bytes(&path, needle);
            files += sub_files;
            found |= sub_found;
        } else if let Ok(bytes) = fs::read(&path) {
            files += 1;
            if bytes.windows(needle.len()).any(|window| window == needle) {
                found = true;
            }
        }
    }
    (files, found)
}

#[derive(Clone)]
struct SharedLog {
    path: PathBuf,
    bytes: Arc<Mutex<Vec<u8>>>,
}

struct SharedLogWriter(SharedLog);

impl Write for SharedLogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.bytes.lock().unwrap().extend_from_slice(buf);
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.0.path)?;
        file.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn copied_link_offered_once_ac1() {
    let env = harness().await;
    enable_clipboard(&env, 1, true).await;

    let clip = Arc::new(FakeClipboard::with_text("https://a.com/x.zip"));
    let mut rx = env.events.0.subscribe();
    let (end, stop) = watch::channel(false);

    let handle = tokio::spawn(watch_clipboard(
        env.pool.clone(),
        clip.clone(),
        env.events.clone(),
        Stop(stop),
    ));

    let first = next_clipboard_event(&mut rx).await;
    assert_eq!(
        first,
        Event::Module {
            name: "capture.clipboard".to_owned(),
            version: 1,
            subject: String::new(),
            data: json!({ "link": "https://a.com/x.zip" }),
        }
    );

    // Copy the exact same link a second time and let several poll intervals pass.
    clip.set(Some("https://a.com/x.zip".to_owned()));
    for _ in 0..5 {
        tick_once(&clip).await;
    }

    assert!(
        rx.try_recv().is_err(),
        "copying the same link twice must not emit a second offer"
    );
    assert!(clip.reads() >= 6);

    end.send_replace(true);
    handle.await.expect("watcher exited cleanly");

    let stored = outbox_clipboard_events(&env.pool).await;
    assert_eq!(stored, vec![clipboard_event("https://a.com/x.zip")]);
}

#[tokio::test(start_paused = true)]
async fn copied_password_ignored_and_not_stored_ac2() {
    let env = harness().await;
    enable_clipboard(&env, 1, true).await;

    let log_path = env.dir.path().join("watch.log");
    let log = SharedLog {
        path: log_path,
        bytes: Arc::new(Mutex::new(Vec::new())),
    };
    let make_log = log.clone();
    let subscriber = tracing_subscriber::registry().with(xd_tool_kit::log::layer(move || {
        SharedLogWriter(make_log.clone())
    }));
    let guard = subscriber.set_default();

    let clip = Arc::new(FakeClipboard::with_text("Hunter2!"));
    let mut rx = env.events.0.subscribe();
    let (end, stop) = watch::channel(false);

    let handle = tokio::spawn(watch_clipboard(
        env.pool.clone(),
        clip.clone(),
        env.events.clone(),
        Stop(stop),
    ));

    // Wait for initial tick, then advance one full minute (60 ticks at 1 second each).
    wait_for_reads(&clip, 1).await;
    for _ in 0..60 {
        tick_once(&clip).await;
    }

    end.send_replace(true);
    handle.await.expect("watcher exited cleanly");

    assert!(
        clip.reads() >= 60,
        "expected at least 60 polls, got {}",
        clip.reads()
    );
    assert!(
        rx.try_recv().is_err(),
        "copied password must never produce an event"
    );
    assert!(
        outbox_clipboard_events(&env.pool).await.is_empty(),
        "copied password must never enter outbox"
    );

    // Drop pool and subscriber before scanning files so SQLite flushes and closes handles on Windows.
    let Harness { dir, pool, events } = env;
    drop(pool);
    drop(events);
    drop(guard);

    let log_bytes = log.bytes.lock().unwrap().clone();
    assert!(
        !log_bytes
            .windows(b"Hunter2!".len())
            .any(|w| w == b"Hunter2!"),
        "password leaked into log buffer"
    );
    let (scanned_files, leaked) = scan_dir_for_bytes(dir.path(), b"Hunter2!");
    assert!(scanned_files >= 1, "expected at least xd.db in temp dir");
    assert!(!leaked, "password leaked into a file on disk");
}

#[test]
fn test_offer_accepts_valid_links_and_deduplicates() {
    assert_eq!(POLL_INTERVAL, Duration::from_secs(1));

    let on = Policy {
        clipboard: true,
        ..Policy::default()
    };

    for (raw, expected) in [
        ("https://a.com/x.zip", "https://a.com/x.zip"),
        ("  https://a.com/x.zip\r\n", "https://a.com/x.zip"),
        (
            "http://a.com/video.mp4?token=1#top",
            "http://a.com/video.mp4?token=1#top",
        ),
        (
            "ftp://files.a.com/archive.7z",
            "ftp://files.a.com/archive.7z",
        ),
        (
            "sftp://files.a.com/image.iso",
            "sftp://files.a.com/image.iso",
        ),
    ] {
        assert_eq!(offer(raw, "", &on).as_deref(), Some(expected), "{raw:?}");
    }

    assert_eq!(
        offer("https://a.com/x.zip", "https://a.com/x.zip", &on),
        None
    );
    assert_eq!(
        offer(" https://a.com/x.zip\n", "https://a.com/x.zip", &on),
        None
    );
}

#[test]
fn test_offer_rejects_non_links_and_unsupported_urls() {
    let on = Policy {
        clipboard: true,
        ..Policy::default()
    };

    for rejected in [
        "",
        "   ",
        "Hunter2!",
        "plain text sentence",
        "see https://a.com/x.zip",
        "https://a.com/x.zip https://b.com/y.zip",
        "https://a.com/x.zip\nhttps://b.com/y.zip",
        "file:///tmp/x.zip",
        "javascript:alert(1)",
        "mailto:user@a.com",
        "custom://a.com/x.zip",
        "http://:bad/x.zip",
        "sftp://user@/x.zip",
        "https://example.com",
        "https://example.com/",
        "https://example.com/about",
        "https://example.com/dir.v1/",
        "https://example.com/.hidden",
        "https://example.com/trailing.",
        "https://a.com/readme.txt",
        "https://a.com/index.html",
    ] {
        assert_eq!(
            offer(rejected, "", &on),
            None,
            "expected None for {rejected:?}"
        );
    }
}

#[test]
fn test_offer_enforces_capture_policy_decide() {
    // Off by default (clipboard: false).
    let off = Policy::default();
    assert!(!off.clipboard);
    assert_eq!(offer("https://a.com/x.zip", "", &off), None);

    // Master switch off disables clipboard offers via policy::decide.
    let disabled = Policy {
        enabled: false,
        clipboard: true,
        ..Policy::default()
    };
    assert_eq!(offer("https://a.com/x.zip", "", &disabled), None);

    // skip_sites and site_rules are respected through policy::decide.
    let skipped = Policy {
        clipboard: true,
        skip_sites: vec!["bank.vn".to_owned()],
        ..Policy::default()
    };
    assert_eq!(offer("https://bank.vn/statement.zip", "", &skipped), None);
    assert_eq!(
        offer("https://dl.bank.vn/statement.zip", "", &skipped),
        None
    );
    assert_eq!(
        offer("https://other.vn/statement.zip", "", &skipped).as_deref(),
        Some("https://other.vn/statement.zip")
    );

    let site_rule = Policy {
        clipboard: true,
        site_rules: vec![CaptureRule {
            site: "onlypdf.test".to_owned(),
            types: vec!["pdf".to_owned()],
            min_bytes: 0,
            take_inline: false,
        }],
        ..Policy::default()
    };
    assert_eq!(offer("https://onlypdf.test/a.zip", "", &site_rule), None);
    assert_eq!(
        offer("https://onlypdf.test/a.pdf", "", &site_rule).as_deref(),
        Some("https://onlypdf.test/a.pdf")
    );

    // take_inline: false must not block clipboard links.
    let no_inline = Policy {
        clipboard: true,
        take_inline: false,
        ..Policy::default()
    };
    assert_eq!(
        offer("https://a.com/manual.pdf", "", &no_inline).as_deref(),
        Some("https://a.com/manual.pdf")
    );
}

#[tokio::test(start_paused = true)]
async fn test_watch_respects_live_policy_toggle_and_dedup_cycle() {
    let env = harness().await;
    let clip: Arc<FakeClipboard> = Arc::new(FakeClipboard::with_text("https://a.com/x.zip"));
    let clip_trait: Arc<dyn Clipboard> = clip.clone();
    let mut rx = env.events.0.subscribe();
    let (end, stop) = watch::channel(false);

    let handle = tokio::spawn(watch_clipboard(
        env.pool.clone(),
        clip_trait,
        env.events.clone(),
        Stop(stop),
    ));

    // Default policy has clipboard: false -> watcher does not even read the clipboard.
    for _ in 0..3 {
        tokio::time::advance(POLL_INTERVAL).await;
        tokio::task::yield_now().await;
    }
    assert_eq!(clip.reads(), 0);
    assert!(rx.try_recv().is_err());

    // Turn clipboard watching on live via policy update.
    enable_clipboard(&env, 1, true).await;
    assert_eq!(
        next_clipboard_event(&mut rx).await,
        clipboard_event("https://a.com/x.zip")
    );

    // Transient None (e.g. ClipboardOccupied on Windows) must not reset dedup.
    clip.set(None);
    tick_once(&clip).await;
    clip.set(Some("https://a.com/x.zip".to_owned()));
    tick_once(&clip).await;
    assert!(rx.try_recv().is_err());

    // Non-link password in between must be dropped and must not re-trigger the same link.
    clip.set(Some("Hunter2!".to_owned()));
    tick_once(&clip).await;
    clip.set(Some("https://a.com/x.zip".to_owned()));
    tick_once(&clip).await;
    assert!(rx.try_recv().is_err());

    // Different link is offered, and copying the first link afterwards offers it again.
    clip.set(Some("https://b.com/y.pdf".to_owned()));
    tick_once(&clip).await;
    assert_eq!(
        next_clipboard_event(&mut rx).await,
        clipboard_event("https://b.com/y.pdf")
    );

    clip.set(Some("https://a.com/x.zip".to_owned()));
    tick_once(&clip).await;
    assert_eq!(
        next_clipboard_event(&mut rx).await,
        clipboard_event("https://a.com/x.zip")
    );

    // Turn clipboard watching back off -> reads stop increasing.
    enable_clipboard(&env, 2, false).await;
    let _ = rx.recv().await;
    tokio::task::yield_now().await;
    let reads_before = clip.reads();
    for _ in 0..3 {
        tokio::time::advance(POLL_INTERVAL).await;
        tokio::task::yield_now().await;
    }
    assert_eq!(clip.reads(), reads_before);

    end.send_replace(true);
    handle.await.expect("watcher exited cleanly");
}

#[tokio::test(start_paused = true)]
async fn test_watch_recovers_from_event_lag_and_ignores_unrelated_events() {
    let env = harness().await;
    let clip = Arc::new(FakeClipboard::with_text("https://a.com/x.zip"));
    let (end, stop) = watch::channel(false);

    let handle = tokio::spawn(watch_clipboard(
        env.pool.clone(),
        clip.clone(),
        env.events.clone(),
        Stop(stop),
    ));

    // Unrelated events and malformed policy payloads are ignored cleanly.
    let _ = env.events.0.send(Event::Removed {
        id: "dl_1".to_owned(),
    });
    let _ = env.events.0.send(Event::Module {
        name: "other.event".to_owned(),
        version: 1,
        subject: String::new(),
        data: json!({}),
    });
    let _ = env.events.0.send(Event::Module {
        name: POLICY_CHANGED_EVENT.to_owned(),
        version: 1,
        subject: "capture_policy".to_owned(),
        data: json!({ "not": "a policy" }),
    });
    tokio::time::advance(POLL_INTERVAL).await;
    tokio::task::yield_now().await;
    assert_eq!(clip.reads(), 0);

    // Enable clipboard in the store, then overflow the broadcast channel (cap 4) before yielding
    // so the watcher sees RecvError::Lagged and reloads policy from SQLite.
    enable_clipboard(&env, 1, true).await;
    for i in 0..8 {
        let _ = env.events.0.send(Event::Removed {
            id: format!("dl_lag_{i}"),
        });
    }
    let mut rx = env.events.0.subscribe();
    let offered = next_clipboard_event(&mut rx).await;
    assert_eq!(offered, clipboard_event("https://a.com/x.zip"));

    end.send_replace(true);
    handle.await.expect("watcher exited cleanly");

    // Missing capture_policy table falls back to Policy::default() (clipboard: false).
    env.pool
        .write(|tx| {
            tx.execute_batch("DROP TABLE capture_policy")?;
            Ok(())
        })
        .await
        .unwrap();
    let clip2 = Arc::new(FakeClipboard::with_text("https://a.com/x.zip"));
    let (end2, stop2) = watch::channel(false);
    let handle2 = tokio::spawn(watch_clipboard(
        env.pool.clone(),
        clip2.clone(),
        env.events.clone(),
        Stop(stop2),
    ));
    for _ in 0..2 {
        tokio::time::advance(POLL_INTERVAL).await;
        tokio::task::yield_now().await;
    }
    assert_eq!(clip2.reads(), 0);
    end2.send_replace(true);
    handle2.await.expect("watcher exited cleanly");
}
