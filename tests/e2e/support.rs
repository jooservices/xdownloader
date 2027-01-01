//! The real programs for the end-to-end tests: the engine with its own home folder, the command
//! line, and a valve between them and the fake server that holds the data back on command.
use std::net::SocketAddr;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Child, Command as StdCommand, Stdio};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::task::JoinHandle;
use xd_test_kit::FakeServer;

/// The file of the tests: its name on the server and its size.
pub const PATH: &str = "/a.bin";
pub const SIZE: u64 = 200_000_000;
static BUILD_PROGRAM: Mutex<()> = Mutex::new(());

/// What a run of the command line said.
pub struct Run {
    pub code: i32,
    pub out: String,
    pub err: String,
}

/// One test at a time: each one makes a file of 200 MB and runs three programs, so several at once
/// would only make every one of them slower.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A fake server, a home folder, a download folder, and the engine that may be started in it.
pub struct World {
    dir: tempfile::TempDir,
    pub server: FakeServer,
    pub sha256: [u8; 32],
    engine: Option<Child>,
    /// Last, so that the next test starts when this one has cleaned up.
    _turn: tokio::sync::MutexGuard<'static, ()>,
}

fn program(name: &str) -> PathBuf {
    let xdl = PathBuf::from(env!("CARGO_BIN_EXE_xdl"));
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    xdl.with_file_name(file)
}

pub fn build_program(name: &str, package: &str) -> PathBuf {
    let _build = BUILD_PROGRAM.lock().expect("lock helper program builds");
    let path = program(name);
    if !path.exists() {
        let folder = path
            .parent()
            .and_then(Path::parent)
            .expect("a target folder");
        let built = std::process::Command::new(env!("CARGO"))
            .args([
                "build",
                "--locked",
                "--quiet",
                "--package",
                package,
                "--target-dir",
            ])
            .arg(folder)
            .status();
        assert!(
            built.is_ok_and(|status| status.success()),
            "build {package}"
        );
    }
    assert!(path.exists(), "the program is missing: {path:?}");
    path
}

/// The engine is a program of another package, and `cargo test -p xdl` does not build it: it is
/// built beside `xdl` when it is not there.
pub fn engine_program() -> PathBuf {
    build_program("xdownloader", "xdownloader")
}

impl World {
    /// A server with the file `/a.bin` of 200,000,000 bytes.
    pub async fn new() -> Self {
        let turn = TURN.lock().await;
        let server = FakeServer::start(7).await;
        let sha256 = server.file(PATH, SIZE);
        let dir = tempfile::tempdir().expect("a folder");
        std::fs::create_dir_all(dir.path().join("home")).expect("a home folder");
        Self {
            dir,
            server,
            sha256,
            engine: None,
            _turn: turn,
        }
    }

    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// The folder the engine saves into: it is the "Downloads" of the user of the test.
    pub fn downloads(&self) -> PathBuf {
        self.dir.path().join("user").join("Downloads")
    }

    pub fn user_home(&self) -> PathBuf {
        self.dir.path().join("user")
    }

    pub fn link(&self) -> String {
        format!("{}{PATH}", self.server.url)
    }

    /// The environment of both programs: nothing leaves the temporary folder.
    fn environment(&self, command: &mut Command) {
        let user = self.user_home();
        command
            .env("XDOWNLOADER_HOME", self.home())
            .env("HOME", &user)
            .env("USERPROFILE", &user)
            .env("XDG_DOWNLOAD_DIR", self.downloads());
    }

    fn process_environment(&self, command: &mut StdCommand) {
        let user = self.user_home();
        command
            .env("XDOWNLOADER_HOME", self.home())
            .env("HOME", &user)
            .env("USERPROFILE", &user)
            .env("XDG_DOWNLOAD_DIR", self.downloads());
    }

    /// Starts the engine on port 0 and returns when `/health` reports ready.
    pub async fn start_engine(&mut self) {
        let mut command = StdCommand::new(engine_program());
        command
            .args(["--no-browser", "--listen", "127.0.0.1:0", "--home"])
            .arg(self.home())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.process_environment(&mut command);
        let child = command.spawn().expect("start the engine");
        let pid = child.id();
        self.engine = Some(child);
        let file = self.home().join("engine.json");
        loop {
            if let Some(status) = self
                .engine
                .as_mut()
                .expect("the engine process")
                .try_wait()
                .expect("check the engine process")
            {
                panic!("the engine ended before readiness: {status}");
            }
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if json["pid"] == pid && engine_ready(json["port"].as_u64().unwrap_or_default()).await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Ends the engine at once, as a crash or a power cut would.
    pub async fn kill_engine(&mut self) {
        let mut child = self.engine.take().expect("a running engine");
        child.kill().expect("kill the engine");
        child.wait().expect("wait for the engine");
    }

    /// One run of `xdl`.
    pub async fn xdl(&self, words: &[&str]) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_xdl"));
        command.args(words).stdin(Stdio::null());
        self.environment(&mut command);
        let output = command.output().await.expect("run xdl");
        Run {
            code: output.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// The id that `xdl add` printed.
    pub fn id_of(run: &Run) -> String {
        run.out.lines().next().unwrap_or_default().trim().to_owned()
    }

    /// The download as `xdl list --json` shows it.
    pub async fn item(&self, id: &str) -> Value {
        let run = self.xdl(&["list", "--json"]).await;
        assert_eq!(run.code, 0, "{}", run.err);
        let page: Value = serde_json::from_str(&run.out).expect("a document");
        let items = page["items"].as_array().cloned().unwrap_or_default();
        items
            .into_iter()
            .find(|item| item["id"] == id)
            .expect("the download is listed")
    }

    /// Waits until the download has this state; no clock decides, but a download that ended in
    /// another final state can never get there, so that ends the wait.
    pub async fn wait_for(&self, id: &str, state: &str) -> Value {
        loop {
            let item = self.item(id).await;
            if item["state"] == state {
                return item;
            }
            let ended = matches!(item["state"].as_str(), Some("completed" | "failed"));
            assert!(!ended, "the download did not become {state}: {item}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Waits until at least `bytes` of the download are done.
    pub async fn wait_done_at_least(&self, id: &str, bytes: u64) {
        while self.item(id).await["done"].as_u64().unwrap_or_default() < bytes {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// The SHA-256 of the file that was saved.
    pub fn saved(&self) -> [u8; 32] {
        sha256_of(&self.downloads().join("Khác").join("a.bin"))
    }

    /// The ranges the server was asked for, in order.
    pub fn requested(&self) -> Vec<Range<u64>> {
        let seen = self.server.requests.lock().expect("the list");
        seen.iter()
            .filter(|request| request.path == PATH)
            .filter_map(|request| request.range.clone())
            .collect()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let Some(mut child) = self.engine.take() else {
            return;
        };
        let _ = child.kill();
        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
}

async fn engine_ready(port: u64) -> bool {
    let Ok(port) = u16::try_from(port) else {
        return false;
    };
    if port == 0 {
        return false;
    }
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)).await else {
        return false;
    };
    let request = format!(
        "GET /api/v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).await.is_err() {
        return false;
    }
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.is_ok()
        && answer.starts_with("HTTP/1.1 200")
        && answer.contains("\"status\":\"ready\"")
}

pub fn sha256_of(path: &Path) -> [u8; 32] {
    use std::io::Read;
    let mut file = std::fs::File::open(path).expect("the saved file");
    let mut hash = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer).expect("read it");
        if read == 0 {
            return hash.finalize().into();
        }
        hash.update(&buffer[..read]);
    }
}

/// The bytes that at least one range holds, and the bytes that more than one range holds.
pub fn coverage(ranges: &[Range<u64>]) -> (u64, u64) {
    let mut sorted = ranges.to_vec();
    sorted.sort_by_key(|range| range.start);
    let mut union = 0;
    let mut end = 0;
    for range in sorted {
        let start = range.start.max(end);
        union += range.end.saturating_sub(start);
        end = end.max(range.end);
    }
    let total: u64 = ranges.iter().map(|range| range.end - range.start).sum();
    (union, total - union)
}

/// Passes the answers of the server on, but only up to a limit of bytes; the rest waits until the
/// valve is opened. So a test can pause or kill a download at a place it knows.
pub struct Valve {
    pub url: String,
    passed: Arc<AtomicU64>,
    limit: Arc<AtomicU64>,
    task: JoinHandle<()>,
}

impl Valve {
    /// A valve in front of `server`, closed after `limit` bytes.
    pub async fn start(server: &FakeServer, limit: u64) -> Self {
        let upstream: SocketAddr = server
            .url
            .trim_start_matches("http://")
            .parse()
            .expect("the address of the server");
        let socket = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let url = format!("http://{}", socket.local_addr().expect("its address"));
        let passed = Arc::new(AtomicU64::new(0));
        let limit = Arc::new(AtomicU64::new(limit));
        let counts = (passed.clone(), limit.clone());
        let task = tokio::spawn(async move {
            while let Ok((client, _)) = socket.accept().await {
                tokio::spawn(relay(client, upstream, counts.clone()));
            }
        });
        Self {
            url,
            passed,
            limit,
            task,
        }
    }

    pub fn passed(&self) -> u64 {
        self.passed.load(Ordering::SeqCst)
    }

    /// Lets everything pass.
    pub fn open(&self) {
        self.limit.store(u64::MAX, Ordering::SeqCst);
    }

    /// Waits until the valve holds data back.
    pub async fn closed(&self) {
        while self.passed() < self.limit.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

impl Drop for Valve {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn relay(
    mut client: TcpStream,
    upstream: SocketAddr,
    counts: (Arc<AtomicU64>, Arc<AtomicU64>),
) {
    let Ok(mut server) = TcpStream::connect(upstream).await else {
        return;
    };
    let (mut from_client, mut to_client) = client.split();
    let (mut from_server, mut to_server) = server.split();
    let requests = tokio::io::copy(&mut from_client, &mut to_server);
    let answers = async {
        let mut buffer = vec![0_u8; 16 * 1024];
        loop {
            let read = from_server.read(&mut buffer).await.unwrap_or(0);
            if read == 0 {
                return;
            }
            let mut sent = 0;
            while sent < read {
                let room = counts.1.load(Ordering::SeqCst)
                    - counts
                        .0
                        .load(Ordering::SeqCst)
                        .min(counts.1.load(Ordering::SeqCst));
                if room == 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    continue;
                }
                let take = usize::try_from(room).unwrap_or(usize::MAX).min(read - sent);
                if to_client
                    .write_all(&buffer[sent..sent + take])
                    .await
                    .is_err()
                {
                    return;
                }
                counts.0.fetch_add(take as u64, Ordering::SeqCst);
                sent += take;
            }
        }
    };
    // A client may close its sending side and still wait for the answer.
    let _ = tokio::join!(requests, answers);
}
