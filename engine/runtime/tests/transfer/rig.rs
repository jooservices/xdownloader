//! The engine, a source that misbehaves on command, and a client of the API.
use std::net::SocketAddr;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::stream;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use xd_core::control::{Failure, Stop};
use xd_core::lane::Lanes;
use xd_core::lane::{Endpoint, Lane, LaneError, Stream};
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError};
use xd_core::resume::Validator;
use xd_core::source::{
    ByteStream, Fit, Item, Managed, ManagedSource, Opened, Probe, RangedSource, Request, Source,
    SourceError, Transfer,
};
use xd_platform_os::Clipboard;
use xd_platform_os::fake::{FakeClipboard, FakeOs};
use xd_runtime::http::Listen;
use xd_runtime::{Clock, Computer, Options, StartError, serve_with_clipboard, serve_with_clock};

/// The byte of the fake file at a position.
pub fn byte(position: u64) -> u8 {
    u8::try_from(position % 251).unwrap_or_default()
}

/// The byte of the fake file at a position with a version salt.
pub fn byte_with(position: u64, salt: u8) -> u8 {
    byte(position).wrapping_add(salt)
}

/// What the fake server does.
#[derive(Clone)]
pub struct Plan {
    pub size: Option<u64>,
    pub resumable: bool,
    pub etag: Option<&'static str>,
    pub no_items: bool,
    pub probe_error: Option<&'static str>,
    pub open_error: Option<SourceKind>,
    /// What happens after this many bytes of a range.
    pub after: Option<(u64, Ending)>,
    /// The server answers from the first byte, whatever was asked.
    pub from_start: bool,
    /// Offset added to every byte so redownloads can serve distinct content.
    pub salt: u8,
    /// The byte at a position, instead of the fake file: a file too big to keep in memory.
    pub body: Option<Body>,
}

/// The byte of a virtual file at a position.
pub type Body = Arc<dyn Fn(u64) -> u8 + Send + Sync>;

impl Plan {
    /// The bytes from `from` to `to` of what the server serves.
    fn bytes(&self, from: u64, to: u64) -> Bytes {
        let at = |position| match &self.body {
            Some(body) => body(position),
            None => byte_with(position, self.salt),
        };
        Bytes::from((from..to).map(at).collect::<Vec<u8>>())
    }
}

#[derive(Clone)]
pub enum Ending {
    /// The connection breaks.
    Cut,
    /// Nothing arrives any more, and nothing ends.
    Hang,
    /// The answer ends early, without an error.
    Short,
    /// Waits until the watch channel becomes `true`, then sends the rest of the file.
    Wait(watch::Receiver<bool>),
}

#[derive(Clone, Copy)]
pub enum SourceKind {
    Busy,
}

impl Plan {
    pub fn file(size: u64) -> Self {
        Self {
            size: Some(size),
            resumable: true,
            etag: Some("\"v1\""),
            no_items: false,
            probe_error: None,
            open_error: None,
            after: None,
            from_start: false,
            salt: 0,
            body: None,
        }
    }
}

/// What the test controls and what it sees.
pub struct Script {
    pub plan: Mutex<Plan>,
    pub asked: Mutex<Vec<Range<u64>>>,
    pub probes: AtomicU64,
    pub sent: AtomicU64,
}

impl Script {
    pub fn new(plan: Plan) -> Arc<Self> {
        Arc::new(Self {
            plan: Mutex::new(plan),
            asked: Mutex::default(),
            probes: AtomicU64::new(0),
            sent: AtomicU64::new(0),
        })
    }

    pub fn change(&self, edit: impl FnOnce(&mut Plan)) {
        edit(&mut self.plan.lock().unwrap());
    }

    pub fn ranges(&self) -> Vec<Range<u64>> {
        self.asked.lock().unwrap().clone()
    }
}

struct FakeSource {
    script: Arc<Script>,
    scheme: &'static str,
    name: &'static str,
}

#[async_trait]
impl Source for FakeSource {
    fn id(&self) -> &str {
        self.name
    }

    fn fit(&self, req: &Request) -> Fit {
        if req
            .link
            .get(..self.scheme.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(self.scheme))
        {
            Fit::Generic
        } else {
            Fit::No
        }
    }

    async fn probe(&self, _req: &Request, _lane: &dyn Lane) -> Result<Probe, SourceError> {
        self.script.probes.fetch_add(1, Ordering::SeqCst);
        let plan = self.script.plan.lock().unwrap().clone();
        if let Some(code) = plan.probe_error {
            return Err(SourceError::Permanent(Failure::new(code)));
        }
        let items = if plan.no_items {
            vec![]
        } else {
            vec![Item {
                name: "a.bin".into(),
                size: plan.size,
                validator: plan.etag.map(|value| Validator {
                    value: value.into(),
                    strong: true,
                }),
                modified: None,
                content_type: None,
                digests: vec![],
                mirrors: vec![],
            }]
        };
        Ok(Probe {
            items,
            resumable: plan.resumable,
        })
    }

    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(self)
    }
}

#[async_trait]
impl RangedSource for FakeSource {
    async fn open(
        &self,
        _req: &Request,
        item: &Item,
        range: Range<u64>,
        _lane: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        self.script.asked.lock().unwrap().push(range.clone());
        let plan = self.script.plan.lock().unwrap().clone();
        if plan.open_error.is_some() {
            return Err(SourceError::Transient {
                reason: xd_core::source::TransientReason::Interrupted,
                retry_after_secs: Some(7),
            });
        }
        let start = if plan.from_start { 0 } else { range.start };
        let limit = plan.after.as_ref().map_or(u64::MAX, |(bytes, _)| *bytes);
        let end = range.end.min(range.start.saturating_add(limit));
        let script = self.script.clone();
        let chunks: Vec<Result<Bytes, SourceError>> = (start..end)
            .step_by(16 * 1024)
            .map(|from| Ok(plan.bytes(from, (from + 16 * 1024).min(end))))
            .collect();
        let ending: ByteStream = match plan.after.clone() {
            Some((_, Ending::Cut)) => stream::iter(chunks)
                .chain(stream::iter([Err(SourceError::Transient {
                    reason: xd_core::source::TransientReason::Interrupted,
                    retry_after_secs: None,
                })]))
                .boxed(),
            Some((_, Ending::Hang)) => stream::iter(chunks).chain(stream::pending()).boxed(),
            Some((_, Ending::Wait(mut gate))) => {
                let tail: Vec<Result<Bytes, SourceError>> = (end..range.end)
                    .step_by(16 * 1024)
                    .map(|from| Ok(plan.bytes(from, (from + 16 * 1024).min(range.end))))
                    .collect();
                stream::iter(chunks)
                    .chain(
                        stream::once(async move {
                            let _ = gate.wait_for(|open| *open).await;
                            stream::iter(tail)
                        })
                        .flatten(),
                    )
                    .boxed()
            }
            _ => stream::iter(chunks).boxed(),
        };
        let counted = ending.inspect(move |chunk| {
            if let Ok(data) = chunk {
                script.sent.fetch_add(data.len() as u64, Ordering::SeqCst);
            }
        });
        Ok(Opened {
            stream: counted.boxed(),
            start,
            size: item.size,
            validator: item.validator.clone(),
        })
    }
}

/// A source that runs its own transfer: the core cannot ask it for ranges.
struct OwnTransfer;

#[async_trait]
impl Source for OwnTransfer {
    fn id(&self) -> &str {
        "own"
    }

    fn fit(&self, req: &Request) -> Fit {
        if req.link.starts_with("own") {
            Fit::Generic
        } else {
            Fit::No
        }
    }

    async fn probe(&self, _req: &Request, _lane: &dyn Lane) -> Result<Probe, SourceError> {
        Ok(Probe {
            items: vec![],
            resumable: true,
        })
    }

    fn transfer(&self) -> Transfer<'_> {
        Transfer::Managed(self)
    }
}

#[async_trait]
impl ManagedSource for OwnTransfer {
    async fn run(
        &self,
        _req: &Request,
        _lanes: &dyn Lanes,
        _cx: Managed<'_>,
    ) -> Result<(), SourceError> {
        Ok(())
    }
}

struct FakeLane;

#[async_trait]
impl Lane for FakeLane {
    fn id(&self) -> &str {
        "fake"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Refused)
    }
}

/// A module with these sources, and a lane when `lane` is set.
struct Pack {
    id: &'static str,
    sources: Vec<Arc<dyn Source>>,
    lane: bool,
}

#[async_trait]
impl Module for Pack {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: self.id,
            requires: &[],
            capabilities: &[],
            settings_schema: "{}",
        }
    }

    async fn start(&self, _cx: Context) -> Result<Contributions, ModuleError> {
        let mut adds = Contributions::default();
        adds.sources.clone_from(&self.sources);
        if self.lane {
            adds.lanes.push(Arc::new(FakeLane));
        }
        Ok(adds)
    }
}

/// Which modules the engine starts with.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Setup {
    /// One source for `fake://` and one lane.
    Normal,
    /// Two sources that fit `fake://` equally well.
    Twins,
    /// A source, and no lane.
    NoLane,
    /// Fake sources for `fake://` and `http://` (no network).
    FakeHttp,
    /// The real HTTP source and direct lane (for local fake HTTP servers).
    RealHttp,
}

fn modules(script: &Arc<Script>, parts: Setup) -> Vec<Arc<dyn xd_core::module::Module>> {
    if parts == Setup::RealHttp {
        let module = Pack {
            id: "http",
            sources: vec![Arc::new(xd_source_http::HttpSource::new())],
            lane: false,
        };
        struct DirectPack;
        #[async_trait]
        impl Module for DirectPack {
            fn manifest(&self) -> Manifest {
                Manifest {
                    id: "direct",
                    requires: &[],
                    capabilities: &[],
                    settings_schema: "{}",
                }
            }
            async fn start(&self, _cx: Context) -> Result<Contributions, ModuleError> {
                let mut adds = Contributions::default();
                adds.lanes.push(Arc::new(xd_lane_direct::DirectLane));
                Ok(adds)
            }
        }
        return vec![Arc::new(DirectPack), Arc::new(module)];
    }
    let fake = |scheme, name| -> Arc<dyn Source> {
        Arc::new(FakeSource {
            script: script.clone(),
            scheme,
            name,
        })
    };
    let own: Arc<dyn Source> = Arc::new(OwnTransfer);
    let mut sources = vec![fake("fake://", "fake"), own];
    if parts == Setup::Twins {
        sources.push(fake("fake://", "twin"));
    }
    if parts == Setup::FakeHttp {
        sources.push(fake("http://", "fake-http"));
    }
    let module = Pack {
        id: "fake",
        sources,
        lane: parts != Setup::NoLane,
    };
    vec![Arc::new(module)]
}

/// A running engine.
pub struct Engine {
    pub dir: TempDir,
    pub script: Arc<Script>,
    port: u16,
    key: String,
    stop: watch::Sender<bool>,
    task: JoinHandle<Result<(), StartError>>,
}

async fn ready(port: u16) -> bool {
    let Ok(mut socket) = TcpStream::connect(("127.0.0.1", port)).await else {
        return false;
    };
    let request = format!(
        "GET /api/v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    if socket.write_all(request.as_bytes()).await.is_err() {
        return false;
    }
    let mut answer = String::new();
    socket.read_to_string(&mut answer).await.is_ok()
        && answer.starts_with("HTTP/1.1 200")
        && answer.contains("\"status\":\"ready\"")
}

impl Engine {
    pub async fn start(script: &Arc<Script>) -> Self {
        Self::start_in(tempfile::tempdir().unwrap(), script, Setup::Normal).await
    }

    pub async fn with(script: &Arc<Script>, parts: Setup) -> Self {
        Self::start_in(tempfile::tempdir().unwrap(), script, parts).await
    }

    pub async fn with_clipboard(
        script: &Arc<Script>,
        parts: Setup,
        clipboard: Arc<dyn Clipboard>,
    ) -> Self {
        let engine =
            Self::sorting_in_with(tempfile::tempdir().unwrap(), script, parts, clipboard).await;
        engine.call("DELETE", "/categories/c_other", None).await;
        engine
    }

    pub async fn with_clock(script: &Arc<Script>, clock: Clock) -> Self {
        Self::with_clock_in(tempfile::tempdir().unwrap(), script, clock).await
    }

    pub async fn with_clock_in(dir: TempDir, script: &Arc<Script>, clock: Clock) -> Self {
        let engine = Self::sorting_in_with_clock(
            dir,
            script,
            Setup::Normal,
            Arc::new(FakeClipboard::default()),
            Some(clock),
        )
        .await;
        engine.call("DELETE", "/categories/c_other", None).await;
        engine
    }

    /// Starts in a folder that may hold the home folder of an engine that ended.
    ///
    /// The category that catches every file is removed, so a file of an unknown type stays in the
    /// default folder; the tests of the categories use [`Self::sorting`].
    pub async fn start_in(dir: TempDir, script: &Arc<Script>, parts: Setup) -> Self {
        let engine = Self::sorting_in(dir, script, parts).await;
        // 404 when an engine that started before in this folder has removed it already.
        engine.call("DELETE", "/categories/c_other", None).await;
        engine
    }

    /// An engine with the six start categories.
    pub async fn sorting(script: &Arc<Script>) -> Self {
        Self::sorting_in(tempfile::tempdir().unwrap(), script, Setup::Normal).await
    }

    async fn sorting_in(dir: TempDir, script: &Arc<Script>, parts: Setup) -> Self {
        Self::sorting_in_with(dir, script, parts, Arc::new(FakeClipboard::default())).await
    }

    async fn sorting_in_with(
        dir: TempDir,
        script: &Arc<Script>,
        parts: Setup,
        clipboard: Arc<dyn Clipboard>,
    ) -> Self {
        Self::sorting_in_with_clock(dir, script, parts, clipboard, None).await
    }

    async fn sorting_in_with_clock(
        dir: TempDir,
        script: &Arc<Script>,
        parts: Setup,
        clipboard: Arc<dyn Clipboard>,
        clock: Option<Clock>,
    ) -> Self {
        let home = dir.path().join("home");
        let (stop, rx) = watch::channel(false);
        let options = Options {
            rule_keys: Vec::new(),
            home: home.clone(),
            port: 0,
            open_browser: false,
            web_dir: None,
            listen: Some(Listen {
                address: SocketAddr::from(([127, 0, 0, 1], 0)),
                allow_remote: false,
            }),
        };
        let computer = Computer {
            os: Arc::new(FakeOs::default()),
            folder: dir.path().join("downloads"),
        };
        let all = modules(script, parts);
        let mut task = match clock {
            Some(clock) => tokio::spawn(serve_with_clock(
                options,
                Stop(rx),
                all,
                computer,
                clipboard,
                clock,
            )),
            None => tokio::spawn(serve_with_clipboard(
                options,
                Stop(rx),
                all,
                computer,
                clipboard,
            )),
        };
        let port = loop {
            let text = std::fs::read_to_string(home.join("engine.json")).unwrap_or_default();
            let file: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if file["pid"] == std::process::id()
                && let Some(port) = file["port"]
                    .as_u64()
                    .and_then(|port| u16::try_from(port).ok())
                    .filter(|&port| port > 0)
                && ready(port).await
            {
                break port;
            }
            tokio::select! {
                result = &mut task => panic!("the engine ended before readiness: {result:?}"),
                () = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        };
        let key = std::fs::read_to_string(home.join("engine.key")).unwrap();
        Self {
            dir,
            script: script.clone(),
            port,
            key,
            stop,
            task,
        }
    }

    /// Stops the engine and gives the folder back, so that another engine can start in it.
    pub async fn end(self) -> TempDir {
        self.stop.send(true).unwrap();
        self.task.await.unwrap().unwrap();
        self.dir
    }

    pub fn folder(&self) -> PathBuf {
        self.dir.path().join("downloads")
    }

    /// One call of the API with the key of this computer: the status and the body.
    pub async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        self.call_with(method, path, body, "").await
    }

    /// [`Self::call`] with more header lines, each ended by `\r\n`.
    pub async fn call_with(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        headers: &str,
    ) -> (u16, Value) {
        let text = body.map(Value::to_string).unwrap_or_default();
        let request = format!(
            "{method} /api/v1{path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\
             Authorization: Bearer {}\r\nContent-Type: application/json\r\n{headers}\
             Content-Length: {}\r\n\r\n{text}",
            self.key,
            text.len()
        );
        let mut socket = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        socket.read_to_string(&mut answer).await.unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str(body).unwrap_or(Value::Null))
    }

    /// Opens `GET /events`: the events and the progress, from now on.
    pub async fn listen(&self) -> Listener {
        let request = format!(
            "GET /api/v1/events HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\n\r\n",
            self.key
        );
        let mut socket = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut listener = Listener {
            socket,
            text: String::new(),
            offset: 0,
        };
        listener.until("\r\n\r\n").await;
        listener
    }

    /// Adds a download that starts at once; returns its id.
    pub async fn add(&self, link: &str) -> String {
        let body = json!({"url": link, "desired_state": "running"});
        let (status, item) = self.call("POST", "/downloads", Some(&body)).await;
        assert_eq!(status, 201, "{item}");
        item["id"].as_str().unwrap().to_owned()
    }

    pub async fn item(&self, id: &str) -> Value {
        self.call("GET", &format!("/downloads/{id}"), None).await.1
    }

    /// The wish of the user: `running` or `paused`.
    pub async fn wish(&self, id: &str, wish: &str) -> (u16, Value) {
        let body = json!({"desired_state": wish});
        self.call("PATCH", &format!("/downloads/{id}"), Some(&body))
            .await
    }

    /// Waits until the download has this state.
    pub async fn until(&self, id: &str, state: &str) -> Value {
        loop {
            let item = self.item(id).await;
            if item["state"] == state {
                return item;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Waits until the source has sent this many bytes.
    pub async fn sent(&self, bytes: u64) {
        while self.script.sent.load(Ordering::SeqCst) < bytes {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    /// An engine with a download of the link `fake://host/a.bin` that was paused after `bytes` bytes
    /// were written. The source hangs after that many bytes, so the pause is what ends the transfer.
    pub async fn paused_at(script: &Arc<Script>, bytes: u64) -> (Self, String) {
        let engine = Self::start(script).await;
        let id = engine.add("fake://host/a.bin").await;
        engine.sent(bytes).await;
        assert_eq!(engine.wish(&id, "paused").await.0, 200);
        engine.until(&id, "paused").await;
        (engine, id)
    }

    pub fn saved(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.folder().join(name)).unwrap()
    }
}

/// The bytes of the fake file.
pub fn content(size: u64) -> Vec<u8> {
    (0..size).map(byte).collect()
}

/// The bytes of the fake file with a version salt.
pub fn content_with(size: u64, salt: u8) -> Vec<u8> {
    (0..size)
        .map(|position| byte_with(position, salt))
        .collect()
}

/// The stream of `GET /events`, read as it comes.
pub struct Listener {
    socket: TcpStream,
    text: String,
    offset: usize,
}

impl Listener {
    /// Reads until the next occurrence of `needle`; the text read so far.
    pub async fn until(&mut self, needle: &str) -> String {
        let mut buffer = [0_u8; 4096];
        loop {
            if let Some(found) = self.text[self.offset..].find(needle) {
                self.offset += found + needle.len();
                return self.text.clone();
            }
            let count = self.socket.read(&mut buffer).await.unwrap();
            assert!(
                count > 0,
                "the stream ended before {needle}:\n{}",
                self.text
            );
            self.text
                .push_str(&String::from_utf8_lossy(&buffer[..count]));
        }
    }
}
