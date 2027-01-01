//! The engine started and stopped in the process of the test.
use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use xd_core::control::Stop;
use xd_runtime::http::Listen;
use xd_runtime::{EngineFile, Options, StartError, acquire, run};

fn options(home: &Path, port: u16) -> Options {
    Options {
        rule_keys: Vec::new(),
        home: home.to_path_buf(),
        port,
        open_browser: false,
        web_dir: None,
        listen: None,
    }
}

fn local(home: &Path) -> Options {
    Options {
        rule_keys: Vec::new(),
        home: home.to_path_buf(),
        port: 0,
        open_browser: false,
        web_dir: None,
        listen: Some(Listen {
            address: SocketAddr::from(([127, 0, 0, 1], 0)),
            allow_remote: false,
        }),
    }
}

fn stop() -> (watch::Sender<bool>, Stop) {
    let (tx, rx) = watch::channel(false);
    (tx, Stop(rx))
}

/// One request on its own connection, with exactly these header lines; the whole answer as text.
async fn request(port: u16, path: &str, headers: &[&str]) -> String {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let head: String = headers.iter().map(|line| format!("{line}\r\n")).collect();
    let request = format!("GET {path} HTTP/1.1\r\n{head}Connection: close\r\n\r\n");
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    socket.read_to_string(&mut answer).await.unwrap();
    answer
}

/// A call without the key of this computer.
async fn get(port: u16, path: &str) -> String {
    request(port, path, &["Host: 127.0.0.1"]).await
}

/// The line of `Authorization` with the key that the engine wrote into its home folder.
fn bearer(home: &Path) -> String {
    let key = std::fs::read_to_string(home.join("engine.key")).unwrap();
    format!("Authorization: Bearer {key}")
}

/// A call with the key of this computer, as the command line sends it.
async fn get_with_key(home: &Path, port: u16, path: &str) -> String {
    request(port, path, &["Host: 127.0.0.1", &bearer(home)]).await
}

async fn failure(home: &Path, port: u16) -> StartError {
    let (_tx, stop) = stop();
    run(options(home, port), stop).await.unwrap_err()
}

#[tokio::test]
async fn it_runs_writes_engine_json_and_stops_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let mut opened = local(dir.path());
    opened.open_browser = true;
    let (port, tx, engine) = running(opened).await;
    let file = EngineFile::read(dir.path()).unwrap();
    assert_eq!((file.port, file.pid), (port, std::process::id()));
    assert_ne!(port, 0);
    assert!(get(port, "/nothing").await.starts_with("HTTP/1.1 401"));
    let unknown = get_with_key(dir.path(), port, "/nothing").await;
    assert!(unknown.starts_with("HTTP/1.1 404"), "{unknown}");
    let health = get(port, "/api/v1/health").await;
    assert!(
        health.starts_with("HTTP/1.1 200") && health.contains("\"ready\""),
        "{health}"
    );
    assert!(
        get(port, "/api/v1/capabilities")
            .await
            .starts_with("HTTP/1.1 401")
    );
    let caps = get_with_key(dir.path(), port, "/api/v1/capabilities").await;
    assert!(
        caps.starts_with("HTTP/1.1 200") && caps.contains("\"modules\""),
        "{caps}"
    );
    assert!(dir.path().join("engine.db").is_file());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("engine.key"))
            .unwrap()
            .len(),
        64
    );
    tx.send(true).unwrap();
    engine.await.unwrap().unwrap();
    assert!(EngineFile::read(dir.path()).is_none());
    let log = std::fs::read_to_string(dir.path().join("logs/engine.log")).unwrap();
    assert!(log.contains("engine started") && log.contains("engine stopped"));
    assert!(log.contains("os.unsupported"));
    acquire(dir.path()).unwrap();
}

#[tokio::test]
async fn a_second_engine_is_refused_with_the_port_of_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let (port, tx, first) = running(local(dir.path())).await;
    match run(local(dir.path()), stop().1).await.unwrap_err() {
        StartError::AlreadyRunning { port: seen } => assert_eq!(seen, port),
        other => panic!("{other}"),
    }
    tx.send(true).unwrap();
    first.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_lock_without_engine_json_reports_port_zero() {
    let dir = tempfile::tempdir().unwrap();
    let _held = acquire(dir.path()).unwrap();
    assert!(matches!(
        acquire(dir.path()),
        Err(StartError::AlreadyRunning { port: 0 })
    ));
}

#[tokio::test]
async fn a_taken_port_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = taken.local_addr().unwrap().port();
    assert!(matches!(
        failure(dir.path(), port).await,
        StartError::PortTaken
    ));
}

#[tokio::test]
async fn a_stale_engine_json_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("engine.json"), "{").unwrap();
    let (_port, tx, engine) = running(local(dir.path())).await;
    tx.send(true).unwrap();
    engine.await.unwrap().unwrap();
}

#[tokio::test]
async fn things_that_cannot_be_made_are_start_errors() {
    for blocker in ["logs", "engine.key", "engine.json"] {
        let dir = tempfile::tempdir().unwrap();
        let place = dir.path().join(blocker);
        if blocker == "logs" {
            std::fs::write(&place, "x").unwrap();
        } else {
            std::fs::create_dir(&place).unwrap();
        }
        let error = run(local(dir.path()), stop().1).await.unwrap_err();
        assert!(matches!(error, StartError::Key(_)), "{blocker}: {error}");
    }
}

#[tokio::test]
async fn a_home_that_is_a_file_is_a_start_error() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f");
    std::fs::write(&file, "x").unwrap();
    assert!(matches!(
        failure(&file.join("home"), 17480).await,
        StartError::Store(_)
    ));
    assert!(acquire(&file.join("home")).is_err());
}

#[tokio::test]
async fn a_database_that_cannot_be_opened_is_a_start_error() {
    // A file that is no database is served as `engine.not_ready` (see tests/backups.rs).
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("engine.db")).unwrap();
    let error = run(local(dir.path()), stop().1).await.unwrap_err();
    assert!(matches!(error, StartError::Store(_)), "{error}");
    assert_eq!(error.exit_code(), 1);
}

#[tokio::test]
async fn a_lock_file_that_cannot_be_opened_is_a_start_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("engine.lock")).unwrap();
    assert!(matches!(acquire(dir.path()), Err(StartError::Store(_))));
}

#[tokio::test]
async fn the_downloads_api_answers_over_the_real_port() {
    let dir = tempfile::tempdir().unwrap();
    let (port, tx, engine) = running(local(dir.path())).await;
    let missing = get_with_key(dir.path(), port, "/api/v1/downloads/dl_none").await;
    assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");
    assert!(missing.contains("download.missing"), "{missing}");
    let roots = get_with_key(dir.path(), port, "/api/v1/storage/roots").await;
    assert!(roots.starts_with("HTTP/1.1 200"), "{roots}");
    assert!(roots.contains("\"id\":\"downloads\""), "{roots}");
    assert!(!roots.contains('\\'), "{roots}");
    let without = get(port, "/api/v1/storage/roots").await;
    assert!(without.starts_with("HTTP/1.1 401"), "{without}");
    assert!(without.contains("access.no_key"), "{without}");
    let foreign = ["Host: evil.com", &bearer(dir.path())];
    let refused = request(port, "/api/v1/storage/roots", &foreign).await;
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    assert!(refused.contains("access.origin"), "{refused}");
    tx.send(true).unwrap();
    engine.await.unwrap().unwrap();
}

/// A build output of the Web UI: the page and one hashed script.
fn built(dir: &Path) -> std::path::PathBuf {
    let web = dir.join("dist");
    std::fs::create_dir_all(web.join("assets")).unwrap();
    std::fs::write(web.join("index.html"), "<html>page</html>").unwrap();
    std::fs::write(web.join("assets/app-1.js"), "run()").unwrap();
    web
}

/// An engine that runs with these options until the returned sender fires; returns its real port.
async fn running(
    options: Options,
) -> (
    u16,
    watch::Sender<bool>,
    tokio::task::JoinHandle<Result<(), StartError>>,
) {
    let home = options.home.clone();
    let (tx, stop) = stop();
    let mut engine = tokio::spawn(run(options, stop));
    let port = loop {
        if let Some(file) = EngineFile::read(&home)
            && file.port > 0
        {
            break file.port;
        }
        tokio::select! {
            result = &mut engine => panic!("the engine ended before readiness: {result:?}"),
            () = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
    };
    (port, tx, engine)
}

#[tokio::test]
async fn the_web_ui_is_served_at_the_root_and_the_api_keeps_its_guard() {
    let dir = tempfile::tempdir().unwrap();
    let mut options = local(dir.path());
    options.web_dir = Some(built(dir.path()));
    let (port, tx, engine) = running(options).await;
    let page = get(port, "/").await;
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("<html>page</html>"), "{page}");
    assert!(page.contains("cache-control: no-cache"), "{page}");
    assert!(page.contains("content-security-policy: default-src 'self'"));
    let deep = get(port, "/downloads/dl_1").await;
    assert!(deep.starts_with("HTTP/1.1 200") && deep.contains("<html>page</html>"));
    let script = get(port, "/assets/app-1.js").await;
    assert!(
        script.contains("immutable") && script.contains("run()"),
        "{script}"
    );
    assert!(
        get(port, "/assets/gone.js")
            .await
            .starts_with("HTTP/1.1 404")
    );
    let roots = get(port, "/api/v1/storage/roots").await;
    assert!(
        roots.starts_with("HTTP/1.1 401") && roots.contains("access.no_key"),
        "{roots}"
    );
    let known = get_with_key(dir.path(), port, "/api/v1/storage/roots").await;
    assert!(known.starts_with("HTTP/1.1 200"), "{known}");
    let unknown = get_with_key(dir.path(), port, "/api/v1/nothing").await;
    assert!(
        unknown.starts_with("HTTP/1.1 404") && !unknown.contains("page"),
        "{unknown}"
    );
    let foreign = request(port, "/", &["Host: example.com"]).await;
    assert!(foreign.starts_with("HTTP/1.1 200"), "{foreign}");
    let rebound = request(
        port,
        "/api/v1/storage/roots",
        &["Host: example.com", &bearer(dir.path())],
    )
    .await;
    assert!(rebound.starts_with("HTTP/1.1 403"), "{rebound}");
    tx.send(true).unwrap();
    engine.await.unwrap().unwrap();
}

#[tokio::test]
async fn without_a_web_dir_the_engine_has_no_page() {
    let dir = tempfile::tempdir().unwrap();
    let (port, tx, engine) = running(local(dir.path())).await;
    let root = get_with_key(dir.path(), port, "/").await;
    assert!(root.starts_with("HTTP/1.1 404"), "{root}");
    tx.send(true).unwrap();
    engine.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_folder_without_the_page_is_a_start_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut options = local(dir.path());
    options.web_dir = Some(dir.path().join("missing"));
    let error = run(options, stop().1).await.unwrap_err();
    assert!(matches!(&error, StartError::WebDir(_)), "{error}");
    assert!(error.to_string().contains("holds no index.html"));
    assert_eq!(error.exit_code(), 1);
    assert!(!dir.path().join("engine.json").exists());
}

fn listening(home: &Path, address: &str, allow_remote: bool) -> Options {
    let mut options = options(home, 0);
    options.web_dir = Some(built(home));
    options.listen = Some(Listen {
        address: address.parse().unwrap(),
        allow_remote,
    });
    options
}

#[tokio::test]
async fn an_address_for_other_devices_needs_the_flag_of_the_owner() {
    let dir = tempfile::tempdir().unwrap();
    let error = run(listening(dir.path(), "0.0.0.0:0", false), stop().1)
        .await
        .unwrap_err();
    assert!(matches!(&error, StartError::NotLocal(_)), "{error}");
    assert!(error.to_string().contains("--allow-remote"), "{error}");
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = taken.local_addr().unwrap().to_string();
    let error = run(listening(dir.path(), &address, false), stop().1)
        .await
        .unwrap_err();
    assert!(matches!(&error, StartError::Listen(_)), "{error}");
    assert!(error.to_string().contains("cannot be opened"), "{error}");
}

#[tokio::test]
async fn a_named_loopback_address_is_opened_and_stays_local() {
    let dir = tempfile::tempdir().unwrap();
    let (port, tx, engine) = running(listening(dir.path(), "127.0.0.1:0", false)).await;
    assert_ne!(port, 0);
    assert!(get(port, "/").await.starts_with("HTTP/1.1 200"));
    let named = ["Host: 192.168.1.5", &bearer(dir.path())];
    let refused = request(port, "/api/v1/storage/roots", &named).await;
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    tx.send(true).unwrap();
    engine.await.unwrap().unwrap();
}

#[tokio::test]
async fn an_address_that_the_owner_opened_still_needs_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let (port, tx, engine) = running(listening(dir.path(), "0.0.0.0:0", true)).await;
    let host = format!("Host: 192.168.1.5:{port}");
    let roots = "/api/v1/storage/roots";
    let page = request(port, "/", &[&host]).await;
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    let without = request(port, roots, &[&host]).await;
    assert!(
        without.starts_with("HTTP/1.1 401") && without.contains("access.no_key"),
        "{without}"
    );
    let key = bearer(dir.path());
    let with = request(port, roots, &[&host, &key]).await;
    assert!(with.starts_with("HTTP/1.1 200"), "{with}");
    let same = format!("Origin: http://192.168.1.5:{port}");
    let same = request(port, roots, &[&host, &key, &same]).await;
    assert!(same.starts_with("HTTP/1.1 200"), "{same}");
    let other = request(port, roots, &[&host, &key, "Origin: http://evil.example"]).await;
    assert!(other.starts_with("HTTP/1.1 403"), "{other}");
    let twice = request(port, roots, &[&host, "Host: other", &key]).await;
    assert!(
        twice.starts_with("HTTP/1.1 400") || twice.starts_with("HTTP/1.1 403"),
        "{twice}"
    );
    tx.send(true).unwrap();
    engine.await.unwrap().unwrap();
}

#[tokio::test]
async fn test_ac1_parallel_engines_bind_port_zero_without_port_taken() {
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..16 {
        tasks.spawn(async {
            let dir = tempfile::tempdir().unwrap();
            let (port, tx, engine) = running(local(dir.path())).await;
            let health = get(port, "/api/v1/health").await;
            assert!(health.starts_with("HTTP/1.1 200"), "{health}");
            (dir, port, tx, engine)
        });
    }
    let mut started = Vec::new();
    let mut ports = HashSet::new();
    while let Some(joined) = tasks.join_next().await {
        let (dir, port, tx, engine) = joined.unwrap();
        assert!(ports.insert(port), "duplicate port {port}");
        started.push((dir, tx, engine));
    }
    assert_eq!(ports.len(), 16);
    for (_dir, tx, engine) in started {
        tx.send(true).unwrap();
        engine.await.unwrap().unwrap();
    }
}
