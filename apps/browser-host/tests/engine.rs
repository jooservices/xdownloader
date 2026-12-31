//! The engine module: how it finds, starts and reads the engine, and the streams it passes on.
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

mod support;
use support::fake_engine;
use xd_browser_host::engine::{Call, Engine, Failure};
use xd_browser_host::message::ToBrowser;

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn engine(home: &Path, program: &str) -> Engine {
    Engine::new(home.to_path_buf(), PathBuf::from(program))
}

fn health() -> Call<'static> {
    Call {
        method: "GET",
        path: "/health",
        headers: &[],
        body: &Value::Null,
    }
}

fn announce(home: &Path, port: u16) {
    std::fs::write(home.join("engine.key"), KEY).unwrap();
    std::fs::write(
        home.join("engine.json"),
        json!({"port": port, "pid": 1}).to_string(),
    )
    .unwrap();
}

/// A server that answers every connection with the bytes, in the pieces given, and hangs up.
async fn serve(pieces: Vec<&'static str>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let pieces = pieces.clone();
            tokio::spawn(async move {
                let mut request = [0_u8; 1024];
                let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut request).await;
                for piece in pieces {
                    let _ = stream.write_all(piece.as_bytes()).await;
                    let _ = stream.flush().await;
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
            });
        }
    });
    port
}

fn chunk(text: &str) -> String {
    format!("{:x}\r\n{text}\r\n", text.len())
}

const STREAM_HEAD: &str =
    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";

#[tokio::test]
async fn nothing_is_known_without_files_and_a_missing_program_does_not_start() {
    let home = TempDir::new().unwrap();
    let missing = engine(home.path(), "/no/such/program");
    assert_eq!(missing.version(), "");
    assert_eq!(missing.port(), None);
    assert_eq!(
        missing.call(&health()).await.unwrap_err(),
        Failure::NotStarted
    );
    assert_eq!(Failure::NotStarted.code(), "engine.not_started");
    assert_eq!(Failure::BadMessage.code(), "host.bad_message");
}

#[tokio::test]
async fn damaged_files_are_the_same_as_no_files() {
    let home = TempDir::new().unwrap();
    std::fs::write(home.path().join("engine.json"), "{").unwrap();
    std::fs::write(home.path().join("engine.key"), "short").unwrap();
    let damaged = engine(home.path(), "/no/such/program");
    assert_eq!(damaged.version(), "");
    assert!(damaged.call(&health()).await.is_err());
    announce(home.path(), 9);
    std::fs::write(home.path().join("engine.key"), "g".repeat(64)).unwrap();
    assert!(damaged.call(&health()).await.is_err());
    std::fs::write(home.path().join("engine.key"), "short").unwrap();
    assert!(damaged.call(&health()).await.is_err());
}

#[tokio::test]
async fn an_engine_that_never_answers_is_not_started() {
    let home = TempDir::new().unwrap();
    std::fs::write(home.path().join("silent"), "").unwrap();
    let dead = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    announce(home.path(), dead);
    let fake = PathBuf::from(env!("CARGO_BIN_EXE_xdownloader-host"));
    // The host program is no engine: it ends at once, so nothing ever answers.
    let result = engine(home.path(), fake.to_str().unwrap())
        .call(&health())
        .await;
    assert_eq!(result.unwrap_err(), Failure::NotStarted);
}

#[tokio::test]
async fn a_known_engine_that_hangs_up_is_not_started() {
    let home = TempDir::new().unwrap();
    announce(home.path(), serve(vec![]).await);
    let result = engine(home.path(), "/no/such/program")
        .call(&health())
        .await;
    assert_eq!(result.unwrap_err(), Failure::NotStarted);
}

#[tokio::test]
async fn the_version_comes_from_engine_json() {
    let home = TempDir::new().unwrap();
    announce(home.path(), 9);
    assert_eq!(engine(home.path(), "x").version(), "");
    assert_eq!(engine(home.path(), "x").port(), Some(9));
    std::fs::write(
        home.path().join("engine.json"),
        json!({"port": 9, "version": "1.2.3"}).to_string(),
    )
    .unwrap();
    assert_eq!(engine(home.path(), "x").version(), "1.2.3");
    assert_eq!(engine(home.path(), "x").port(), Some(9));
}

#[tokio::test]
async fn a_call_that_is_no_request_does_not_start_an_engine() {
    let home = TempDir::new().unwrap();
    let call = Call {
        method: "G ET",
        path: "/health",
        headers: &[],
        body: &Value::Null,
    };
    let error = engine(home.path(), "/no/such/program")
        .call(&call)
        .await
        .unwrap_err();
    assert_eq!(error, Failure::BadMessage);
}

#[tokio::test]
async fn without_an_engine_events_fail_once() {
    let home = TempDir::new().unwrap();
    let (out, mut inbox) = mpsc::unbounded_channel();
    engine(home.path(), "x").events(&[], &out).await;
    assert_eq!(
        inbox.recv().await.unwrap(),
        ToBrowser::fail(0, "engine.not_started")
    );
}

#[tokio::test]
async fn events_in_pieces_with_crlf_and_comments_arrive_whole() {
    let home = TempDir::new().unwrap();
    let pieces = vec![
        STREAM_HEAD,
        "",
        Box::leak(chunk(": a comment\r\n\r\nda").into_boxed_str()),
        Box::leak(
            chunk("ta: {\"n\":1}\r\n\r\ndata: nonsense\n\ndata: {\"n\":2}\n\n").into_boxed_str(),
        ),
        "0\r\nx-end: yes\r\n\r\n",
    ];
    announce(home.path(), serve(pieces).await);
    let (out, mut inbox) = mpsc::unbounded_channel();
    engine(home.path(), "x")
        .events(&["a".into(), "b".into()], &out)
        .await;
    assert_eq!(
        inbox.recv().await.unwrap(),
        ToBrowser::Event {
            event: json!({"n": 1})
        }
    );
    assert_eq!(
        inbox.recv().await.unwrap(),
        ToBrowser::Event {
            event: json!({"n": 2})
        }
    );
    assert!(inbox.try_recv().is_err());
}

#[tokio::test]
async fn a_stream_that_breaks_ends_quietly_and_a_closed_receiver_ends_it() {
    let home = TempDir::new().unwrap();
    let broken = vec![STREAM_HEAD, "ff\r\ndata: {\"n\"", "zz not a chunk"];
    announce(home.path(), serve(broken).await);
    let (out, mut inbox) = mpsc::unbounded_channel();
    engine(home.path(), "x").events(&[], &out).await;
    assert!(inbox.try_recv().is_err());
    let whole = Box::leak(chunk("data: {\"n\":1}\n\ndata: {\"n\":2}\n\n").into_boxed_str());
    announce(home.path(), serve(vec![STREAM_HEAD, whole]).await);
    drop(inbox);
    engine(home.path(), "x").events(&[], &out).await;
}

#[tokio::test]
async fn an_engine_that_refuses_the_stream_is_a_failure() {
    let home = TempDir::new().unwrap();
    let refusal = "HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n";
    announce(home.path(), serve(vec![refusal]).await);
    let (out, mut inbox) = mpsc::unbounded_channel();
    engine(home.path(), "x").events(&[], &out).await;
    assert_eq!(
        inbox.recv().await.unwrap(),
        ToBrowser::fail(0, "engine.not_started")
    );
}

#[tokio::test]
async fn events_of_an_engine_that_cannot_be_reached_are_a_failure() {
    let home = TempDir::new().unwrap();
    announce(home.path(), 9);
    let (out, mut inbox) = mpsc::unbounded_channel();
    engine(home.path(), "x")
        .events(&["a\nb".into()], &out)
        .await;
    let message = inbox.recv().await.unwrap();
    assert!(matches!(message, ToBrowser::Fail { code, .. } if code == "engine.not_started"));
}

#[tokio::test]
async fn an_engine_that_does_not_answer_in_time_is_not_started() {
    let home = TempDir::new().unwrap();
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    announce(home.path(), silent.local_addr().unwrap().port());
    let slow = engine(home.path(), "/no/such/program").answering(Duration::from_millis(100));
    assert_eq!(slow.call(&health()).await.unwrap_err(), Failure::NotStarted);
}

#[tokio::test]
async fn a_program_that_writes_nothing_is_not_started() {
    let home = TempDir::new().unwrap();
    // The host program is no engine: it ends at once and never writes engine.json.
    let program = env!("CARGO_BIN_EXE_xdownloader-host");
    let result = engine(home.path(), program).call(&health()).await;
    assert_eq!(result.unwrap_err(), Failure::NotStarted);
}

const HEALTHY: &str = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 18\r\n\r\n{\"status\":\"ready\"}";

#[tokio::test]
async fn a_start_that_ends_with_three_waits_for_the_engine_that_holds_the_home() {
    let home = TempDir::new().unwrap();
    std::fs::write(home.path().join("yield"), "").unwrap();
    let path = home.path().to_path_buf();
    let asking = tokio::spawn(async move {
        let program = fake_engine();
        Engine::new(path, program).call(&health()).await
    });
    // Only the other engine's readiness releases the host: no clock decides.
    while !home.path().join("started").exists() {
        tokio::task::yield_now().await;
    }
    announce(home.path(), serve(vec![HEALTHY]).await);
    let (status, body) = asking.await.unwrap().unwrap();
    assert_eq!((status, body["status"].as_str()), (200, Some("ready")));
}
