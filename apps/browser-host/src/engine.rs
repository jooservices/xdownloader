//! The engine as the host sees it: find it by `engine.json` and `engine.key`, start it when it
//! does not run, and speak to its API. The key is read here and goes nowhere else.
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::{Method, Request, Response};
use hyper_util::rt::TokioIo;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedSender;

use crate::message::{ENGINE_NOT_STARTED, HOST_BAD_MESSAGE, ToBrowser};

/// The exit code of an engine that finds another one holding its home folder.
const ANOTHER_ENGINE: i32 = 3;
/// How long one request to an engine may take until its answer begins.
const ANSWER: Duration = Duration::from_secs(30);
/// How long `GET /health` of an engine that may be starting may take.
const HEALTH: Duration = Duration::from_secs(2);
const STEP: Duration = Duration::from_millis(25);
const API: &str = "/api/v1";
/// Headers that the host sets itself: the browser may not choose them.
const OWN: [&str; 5] = [
    "host",
    "authorization",
    "content-length",
    "content-type",
    "connection",
];

/// Why a call did not reach the engine; the code goes to the browser.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The engine does not run and could not be started, or hung up.
    NotStarted,
    /// The call cannot be made into a request.
    BadMessage,
}

impl From<std::io::Error> for Failure {
    fn from(_: std::io::Error) -> Self {
        Self::NotStarted
    }
}

impl From<hyper::Error> for Failure {
    fn from(_: hyper::Error) -> Self {
        Self::NotStarted
    }
}

impl From<tokio::time::error::Elapsed> for Failure {
    fn from(_: tokio::time::error::Elapsed) -> Self {
        Self::NotStarted
    }
}

impl Failure {
    /// The code for `ToBrowser::Fail`.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NotStarted => ENGINE_NOT_STARTED,
            Self::BadMessage => HOST_BAD_MESSAGE,
        }
    }
}

#[derive(Deserialize)]
struct EngineFile {
    port: u16,
    #[serde(default)]
    version: String,
}

/// The place and the key of an engine that wrote them.
struct Endpoint {
    port: u16,
    key: String,
}

/// One call of the API, as the extension asked for it.
pub struct Call<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub headers: &'a [(String, String)],
    pub body: &'a Value,
}

/// The engine of one home folder and the program that starts it.
pub struct Engine {
    home: PathBuf,
    program: PathBuf,
    answer: Duration,
}

fn read_key(home: &Path) -> Option<String> {
    let text = std::fs::read_to_string(home.join("engine.key")).ok()?;
    let text = text.trim();
    let whole = text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
    whole.then(|| text.to_owned())
}

fn read_file(home: &Path) -> Option<EngineFile> {
    let text = std::fs::read(home.join("engine.json")).ok()?;
    serde_json::from_slice(&text).ok()
}

fn endpoint(home: &Path) -> Option<Endpoint> {
    Some(Endpoint {
        port: read_file(home)?.port,
        key: read_key(home)?,
    })
}

/// The path of a call below `/api/v1`, once.
fn full_path(path: &str) -> String {
    if path.starts_with(API) {
        path.to_owned()
    } else {
        format!("{API}{path}")
    }
}

fn request(point: &Endpoint, call: &Call<'_>) -> Result<Request<Full<Bytes>>, Failure> {
    let method = Method::from_bytes(call.method.as_bytes()).map_err(|_| Failure::BadMessage)?;
    let mut builder = Request::builder()
        .method(method)
        .uri(full_path(call.path))
        .header("host", format!("127.0.0.1:{}", point.port))
        .header("authorization", format!("Bearer {}", point.key));
    for (name, value) in call.headers {
        if !OWN.contains(&name.to_ascii_lowercase().as_str()) {
            builder = builder.header(name, value);
        }
    }
    let payload = if call.body.is_null() {
        Bytes::new()
    } else {
        builder = builder.header("content-type", "application/json");
        Bytes::from(call.body.to_string())
    };
    builder
        .body(Full::new(payload))
        .map_err(|_| Failure::BadMessage)
}

async fn open(
    point: &Endpoint,
    answer: Duration,
    request: Request<Full<Bytes>>,
) -> Result<Response<Incoming>, Failure> {
    let stream = TcpStream::connect(("127.0.0.1", point.port)).await?;
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(connection);
    let answer = tokio::time::timeout(answer, sender.send_request(request)).await;
    Ok(answer??)
}

async fn exchange(
    point: &Endpoint,
    answer: Duration,
    call: &Call<'_>,
) -> Result<(u16, Value), Failure> {
    let answer = open(point, answer, request(point, call)?).await?;
    let status = answer.status().as_u16();
    let bytes = answer.into_body().collect().await?.to_bytes();
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// Does the engine of this endpoint answer `GET /health`?
async fn healthy(point: &Endpoint) -> bool {
    let call = Call {
        method: "GET",
        path: "/health",
        headers: &[],
        body: &Value::Null,
    };
    let done = tokio::time::timeout(HEALTH, exchange(point, HEALTH, &call)).await;
    matches!(done, Ok(Ok((200, _))))
}

/// No console window on Windows.
#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
}

/// Its own process group, so the end of the host does not end the engine.
#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

/// The values of the data lines of one block of server-sent events, as JSON.
fn event_of(block: &str) -> Option<Value> {
    let lines: Vec<&str> = block
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(str::trim_start)
        .collect();
    serde_json::from_str(&lines.join("\n")).ok()
}

impl Engine {
    /// An engine of `home`, started with `program`.
    #[must_use]
    pub fn new(home: PathBuf, program: PathBuf) -> Self {
        Self {
            home,
            program,
            answer: ANSWER,
        }
    }

    /// The same engine, with `answer` as the time that a request may take until its answer begins.
    #[must_use]
    pub const fn answering(mut self, answer: Duration) -> Self {
        self.answer = answer;
        self
    }

    /// The version that `engine.json` names; empty when no engine wrote one.
    #[must_use]
    pub fn version(&self) -> String {
        read_file(&self.home).map(|f| f.version).unwrap_or_default()
    }

    /// The port in the engine discovery file, if one is known.
    #[must_use]
    pub fn port(&self) -> Option<u16> {
        read_file(&self.home).map(|f| f.port)
    }

    fn spawn(&self) -> Result<Child, Failure> {
        let mut command = Command::new(&self.program);
        command
            .arg("--no-browser")
            .arg("--home")
            .arg(&self.home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        detach(&mut command);
        command.spawn().map_err(|_| Failure::NotStarted)
    }

    /// A new engine, awaited until `/health` answers. Two hosts may start one each: the engine
    /// itself lets only one live (the other ends with code 3), and both find it. A start that ends
    /// with another code can never answer.
    async fn start(&self) -> Result<Endpoint, Failure> {
        let mut child = self.spawn()?;
        loop {
            tokio::time::sleep(STEP).await;
            if let Some(point) = endpoint(&self.home)
                && healthy(&point).await
            {
                return Ok(point);
            }
            let ended = child.try_wait().map_err(|_| Failure::NotStarted)?;
            if ended.is_some_and(|status| status.code() != Some(ANOTHER_ENGINE)) {
                return Err(Failure::NotStarted);
            }
        }
    }

    /// One call: to the engine that is known, else to one that is started first. The answer is
    /// the status and the body as JSON (`null` when it has none).
    ///
    /// # Errors
    /// `Failure::NotStarted` when no engine answers, `Failure::BadMessage` for a call that is no request.
    pub async fn call(&self, call: &Call<'_>) -> Result<(u16, Value), Failure> {
        if let Some(point) = endpoint(&self.home)
            && let Ok(done) = exchange(&point, self.answer, call).await
        {
            return Ok(done);
        }
        request(
            &Endpoint {
                port: 0,
                key: String::new(),
            },
            call,
        )?;
        exchange(&self.start().await?, self.answer, call).await
    }

    /// Sends the events of the running engine on `out` until the stream or the receiver ends.
    /// An engine that does not run is a `Fail` with `engine.not_started`: events never start it.
    pub async fn events(&self, kinds: &[String], out: &UnboundedSender<ToBrowser>) {
        let Some(point) = endpoint(&self.home) else {
            let _ = out.send(ToBrowser::fail(0, ENGINE_NOT_STARTED));
            return;
        };
        if let Err(failure) = self.stream(&point, kinds, out).await {
            let _ = out.send(ToBrowser::fail(0, failure.code()));
        }
    }

    async fn stream(
        &self,
        point: &Endpoint,
        kinds: &[String],
        out: &UnboundedSender<ToBrowser>,
    ) -> Result<(), Failure> {
        let query = utf8_percent_encode(&kinds.join(","), NON_ALPHANUMERIC).to_string();
        let path = if kinds.is_empty() {
            "/events".to_owned()
        } else {
            format!("/events?kinds={query}")
        };
        let call = Call {
            method: "GET",
            path: &path,
            headers: &[],
            body: &Value::Null,
        };
        let answer = open(point, self.answer, request(point, &call)?).await?;
        if !answer.status().is_success() {
            return Err(Failure::NotStarted);
        }
        let mut body = answer.into_body();
        let mut buffer = String::new();
        while let Some(Ok(frame)) = body.frame().await {
            let Ok(data) = frame.into_data() else {
                continue;
            };
            buffer.push_str(&String::from_utf8_lossy(&data).replace("\r\n", "\n"));
            while let Some(end) = buffer.find("\n\n") {
                let block: String = buffer.drain(..end + 2).collect();
                if let Some(event) = event_of(&block)
                    && out.send(ToBrowser::Event { event }).is_err()
                {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}
