//! The client of the Downloads API, and how the engine is found or started.
use std::collections::hash_map::RandomState;
use std::fmt;
use std::fs::{self, OpenOptions, TryLockError};
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Collected, Full};
use hyper::body::Incoming;
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, ETAG, HOST};
use hyper::http::response::Parts;
use hyper::{Method, Request};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::net::TcpStream;

/// How long `/health` or a connection to the port of the engine may take.
const HEALTH: Duration = Duration::from_secs(2);
const START_STEP: Duration = Duration::from_millis(50);
const API: &str = "/api/v1";

/// Why a command did not work.
#[derive(Debug)]
pub enum CliError {
    /// The words are wrong; the text says what and shows the usage.
    Usage(String),
    /// The engine does not answer and could not be started; the text says why.
    NoEngine(String),
    /// The engine answered with an error, or the download failed: the code and the HTTP status.
    Api { status: u16, code: String },
    /// The user ended the wait with Ctrl-C.
    Interrupted,
}

/// One sentence for each code that a command can meet; the catalogue of XDWL-224 replaces it.
const SENTENCES: [(&str, &str); 16] = [
    (
        "source.missing",
        "The link does not lead to a file any more.",
    ),
    ("link.invalid", "The link cannot be used."),
    (
        "folder.not_allowed",
        "The folder is not one of the allowed folders.",
    ),
    ("file.exists", "A file with this name exists already."),
    ("download.missing", "There is no download with this id."),
    ("download.not_resumable", "This download cannot be resumed."),
    (
        "revision.old",
        "The download was changed by someone else; try again.",
    ),
    (
        "revision.missing",
        "The engine asked for the version of the download.",
    ),
    (
        "access.no_key",
        "The engine did not accept the key of this computer.",
    ),
    ("engine.not_ready", "The engine is not ready yet."),
    ("download.failed", "The download failed."),
    (
        "source.interrupted",
        "The connection to the server broke; resume the download to go on.",
    ),
    (
        "batch.too_many",
        "This pattern makes more than the allowed number of links, so split the list.",
    ),
    ("batch.line", "A line of the pasted list is not one link."),
    (
        "rename.conflict",
        "Two files would get the same name, so change the pattern.",
    ),
    ("rename.unfinished", "Only a finished file can be renamed."),
];

fn sentence(code: &str, status: u16) -> String {
    let known = SENTENCES.iter().find(|(known, _)| *known == code);
    known.map_or_else(
        || format!("The engine answered with status {status}."),
        |(_, text)| (*text).to_owned(),
    )
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(text) => f.write_str(text),
            Self::NoEngine(why) => write!(f, "The engine cannot be reached: {why}"),
            Self::Api { status, code } => write!(f, "{code}: {}", sentence(code, *status)),
            Self::Interrupted => f.write_str("Interrupted. The download goes on in the engine."),
        }
    }
}

impl std::error::Error for CliError {}

/// The key of this computer: 64 hexadecimal characters in `engine.key`. It is shown nowhere.
pub struct LocalKey(pub String);

impl fmt::Debug for LocalKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LocalKey(***)")
    }
}

impl LocalKey {
    /// The key that the text of `engine.key` holds; `None` when it is not one.
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let whole = text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
        whole.then(|| Self(text.to_owned()))
    }
}

/// What the engine answered with success.
pub struct Reply {
    pub status: u16,
    pub etag: Option<String>,
    pub body: Value,
}

impl Reply {
    /// The body as `T`; a body of another shape is an error of the answer.
    ///
    /// # Errors
    /// `CliError::Api` with the code `http.<status>`.
    pub fn read<T: DeserializeOwned>(&self) -> Result<T, CliError> {
        serde_json::from_value(self.body.clone()).map_err(|_| unknown(self.status))
    }
}

pub fn unknown(status: u16) -> CliError {
    CliError::Api {
        status,
        code: format!("http.{status}"),
    }
}

/// The error of an answer that is not 2xx: the code of its `Problem`.
fn refusal(status: u16, body: &Value) -> CliError {
    body["code"].as_str().map_or_else(
        || unknown(status),
        |code| CliError::Api {
            status,
            code: code.to_owned(),
        },
    )
}

/// A key for `Idempotency-Key`: 128 random bits from the keys that the system gives `RandomState`.
#[must_use]
pub fn new_idempotency_key() -> String {
    (0..2)
        .map(|n| {
            let mut hash = RandomState::new().build_hasher();
            hash.write_u8(n);
            format!("{:016x}", hash.finish())
        })
        .collect()
}

/// An engine on 127.0.0.1 and the key to speak to it.
pub struct Client {
    base: String,
    key: LocalKey,
}

impl Client {
    fn request(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, String)],
        body: Option<&Value>,
    ) -> Request<Full<Bytes>> {
        let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{API}{path}"))
            .header(HOST, self.base.trim_start_matches("http://"))
            .header(CONTENT_TYPE, "application/json")
            .header(AUTHORIZATION, format!("Bearer {}", self.key.0));
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        request.body(Full::new(payload)).expect("a valid request")
    }

    /// Sends one request below `/api/v1`; a status that is not 2xx is `CliError::Api`.
    ///
    /// # Errors
    /// `CliError::NoEngine` when the engine does not answer, `CliError::Api` for its error answers.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Reply, CliError> {
        let request = self.request(method, path, headers, body);
        let (status, etag, bytes) = self
            .exchange(request)
            .await
            .map_err(|why| CliError::NoEngine(why.to_string()))?;
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if status / 100 == 2 {
            return Ok(Reply { status, etag, body });
        }
        Err(refusal(status, &body))
    }

    /// Opens a `GET` whose answer does not end, such as the stream of events. The body is read
    /// by the caller, frame by frame.
    ///
    /// # Errors
    /// `CliError::NoEngine` when the engine does not answer, `CliError::Api` for its error answers.
    pub async fn stream(
        &self,
        path: &str,
        headers: &[(&str, String)],
    ) -> Result<Incoming, CliError> {
        let request = self.request(Method::GET, path, headers, None);
        let (head, body) = self
            .open(request)
            .await
            .map_err(|why| CliError::NoEngine(why.to_string()))?;
        if head.status.is_success() {
            return Ok(body);
        }
        let bytes = body.collect().await.map(Collected::to_bytes);
        let bytes = bytes.unwrap_or_default();
        Err(refusal(
            head.status.as_u16(),
            &serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        ))
    }

    async fn open(
        &self,
        request: Request<Full<Bytes>>,
    ) -> Result<(Parts, Incoming), Box<dyn std::error::Error + Send + Sync>> {
        let stream = TcpStream::connect(self.base.trim_start_matches("http://")).await?;
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
        tokio::spawn(connection);
        Ok(sender.send_request(request).await?.into_parts())
    }

    async fn exchange(
        &self,
        request: Request<Full<Bytes>>,
    ) -> Result<(u16, Option<String>, Bytes), Box<dyn std::error::Error + Send + Sync>> {
        let (head, body) = self.open(request).await?;
        let etag = head.headers.get(ETAG).and_then(|v| v.to_str().ok());
        let etag = etag.map(str::to_owned);
        Ok((head.status.as_u16(), etag, body.collect().await?.to_bytes()))
    }
}

#[derive(Deserialize)]
struct EngineFile {
    port: u16,
}

/// A client for the engine that `engine.json` and `engine.key` name, when it answers `/health`.
async fn connect(home: &Path) -> Result<Option<Client>, CliError> {
    let Ok(file) = fs::read(home.join("engine.json")) else {
        return Ok(None);
    };
    let Ok(EngineFile { port }) = serde_json::from_slice(&file) else {
        return Ok(None);
    };
    let Ok(key) = fs::read_to_string(home.join("engine.key")) else {
        return Ok(None);
    };
    let Some(key) = LocalKey::parse(&key) else {
        return Ok(None);
    };
    let client = Client {
        base: format!("http://127.0.0.1:{port}"),
        key,
    };
    let health = client.send(Method::GET, "/health", &[], None);
    match tokio::time::timeout(HEALTH, health).await {
        Ok(Ok(_)) => Ok(Some(client)),
        Ok(Err(error @ CliError::Api { .. })) => Err(error),
        Ok(Err(CliError::NoEngine(_))) | Err(_) => Ok(None),
        Ok(Err(error)) => Err(error),
    }
}

/// Whether another engine holds the home lock while it starts or serves requests.
fn engine_running(home: &Path) -> bool {
    let Ok(file) = OpenOptions::new()
        .write(true)
        .open(home.join("engine.lock"))
    else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

/// Does something take a connection on the port that `engine.json` names? Then a new engine would
/// not be wanted: it could not use that port, and the one there is not ours to judge.
async fn port_taken(home: &Path) -> bool {
    let Ok(file) = std::fs::read(home.join("engine.json")) else {
        return false;
    };
    let Ok(EngineFile { port }) = serde_json::from_slice(&file) else {
        return false;
    };
    let open = TcpStream::connect(("127.0.0.1", port));
    tokio::time::timeout(HEALTH, open)
        .await
        .is_ok_and(|done| done.is_ok())
}

/// A path as text with `/` between the parts, on every system.
pub fn shown(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn start(program: &Path, home: &Path) -> Result<Child, CliError> {
    Command::new(program)
        .arg("--no-browser")
        .arg("--home")
        .arg(home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|why| CliError::NoEngine(format!("{} did not start ({why})", shown(program))))
}

struct StartingEngine(Option<Child>);

impl Drop for StartingEngine {
    fn drop(&mut self) {
        let Some(mut child) = self.0.take() else {
            return;
        };
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// `name` in the folder of `exe` when it is there, else `name` alone, found by the system.
fn beside(exe: &Path, name: &str) -> PathBuf {
    let candidate = exe.with_file_name(name);
    if candidate.is_file() {
        return candidate;
    }
    PathBuf::from(name)
}

/// The engine program: `XDL_ENGINE`, else `xdownloader` beside this program, else in the path.
fn program() -> PathBuf {
    let name = format!("xdownloader{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap_or_default();
    std::env::var_os("XDL_ENGINE").map_or_else(|| beside(&exe, &name), PathBuf::from)
}

async fn ensure_with(home: &Path, program: &Path) -> Result<Client, CliError> {
    loop {
        match connect(home).await {
            Ok(Some(client)) => return Ok(client),
            Err(error @ CliError::Api { .. }) => {
                if engine_running(home) {
                    return Err(error);
                }
                if port_taken(home).await {
                    let why =
                        "something answers on the port of engine.json, but it is not the engine";
                    return Err(CliError::NoEngine(why.to_owned()));
                }
                return Err(error);
            }
            Err(CliError::NoEngine(_)) | Ok(None) => {}
            Err(error) => return Err(error),
        }
        if !engine_running(home) {
            break;
        }
        tokio::time::sleep(START_STEP).await;
    }
    if port_taken(home).await {
        let why = "something answers on the port of engine.json, but it is not the engine";
        return Err(CliError::NoEngine(why.to_owned()));
    }
    let mut started = StartingEngine(Some(start(program, home)?));
    loop {
        match connect(home).await {
            Ok(Some(client)) => {
                started.0.take();
                return Ok(client);
            }
            Err(error @ CliError::Api { .. }) => {
                started.0.take();
                return Err(error);
            }
            Err(CliError::NoEngine(_)) | Ok(None) => {}
            Err(error) => return Err(error),
        }
        if let Some(child) = started.0.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) if status.code() == Some(3) => {
                    started.0.take();
                }
                Ok(Some(status)) => {
                    return Err(CliError::NoEngine(format!(
                        "the engine ended with {status}"
                    )));
                }
                Ok(None) => {}
                Err(why) => {
                    return Err(CliError::NoEngine(format!(
                        "the engine process could not be checked ({why})"
                    )));
                }
            }
        }
        tokio::time::sleep(START_STEP).await;
    }
}

/// The engine of this home folder: the one that runs, else a new one that is started with
/// `xdownloader --no-browser`; it is ready when `/health` answers.
///
/// # Errors
/// `CliError::NoEngine` when it cannot be started or ends before it is ready.
pub async fn ensure_engine(home: &Path) -> Result<Client, CliError> {
    ensure_with(home, &program()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn a_failure_shows_the_code_and_one_sentence() {
        let known = CliError::Api {
            status: 200,
            code: "source.missing".into(),
        };
        assert_eq!(
            known.to_string(),
            "source.missing: The link does not lead to a file any more."
        );
        let cut = CliError::Api {
            status: 200,
            code: "source.interrupted".into(),
        };
        assert!(
            cut.to_string()
                .starts_with("source.interrupted: The connection")
        );
        let unknown = CliError::Api {
            status: 500,
            code: "x.y".into(),
        };
        assert_eq!(
            unknown.to_string(),
            "x.y: The engine answered with status 500."
        );
        assert_eq!(CliError::Usage("why".into()).to_string(), "why");
        assert!(
            CliError::NoEngine("late".into())
                .to_string()
                .ends_with("late")
        );
        assert!(CliError::Interrupted.to_string().starts_with("Interrupted"));
    }

    #[test]
    fn every_sentence_is_one_sentence() {
        for (code, text) in SENTENCES {
            assert!(code.contains('.'), "{code}");
            assert!(
                text.ends_with('.') && text.matches('.').count() == 1,
                "{text}"
            );
        }
    }

    #[test]
    fn the_key_is_64_hexadecimal_characters_and_never_shown() {
        let key = LocalKey::parse(&format!("{KEY}\n")).unwrap();
        assert_eq!(key.0, KEY);
        assert_eq!(format!("{key:?}"), "LocalKey(***)");
        assert!(LocalKey::parse("abc").is_none());
        assert!(LocalKey::parse(&"g".repeat(64)).is_none());
    }

    #[test]
    fn answers_become_errors_with_the_code_of_the_problem() {
        let problem = serde_json::json!({"code": "download.missing"});
        let found = format!("{:?}", refusal(404, &problem));
        assert_eq!(found, r#"Api { status: 404, code: "download.missing" }"#);
        let other = format!("{:?}", refusal(502, &Value::Null));
        assert_eq!(other, r#"Api { status: 502, code: "http.502" }"#);
    }

    #[test]
    fn a_body_of_another_shape_is_an_error() {
        let reply = Reply {
            status: 200,
            etag: None,
            body: serde_json::json!("text"),
        };
        assert!(matches!(
            reply.read::<Vec<u8>>(),
            Err(CliError::Api { status: 200, .. })
        ));
        assert_eq!(reply.read::<String>().unwrap(), "text");
    }

    #[test]
    fn idempotency_keys_differ() {
        let (a, b) = (new_idempotency_key(), new_idempotency_key());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }

    #[test]
    fn the_engine_program_is_beside_this_program_or_in_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("xdl");
        assert_eq!(beside(&exe, "xdownloader"), PathBuf::from("xdownloader"));
        std::fs::write(dir.path().join("xdownloader"), "").unwrap();
        assert_eq!(beside(&exe, "xdownloader"), dir.path().join("xdownloader"));
        assert!(program().to_string_lossy().contains("xdownloader"));
    }

    #[test]
    fn paths_are_shown_with_a_slash() {
        assert_eq!(shown(Path::new("a\\b/c")), "a/b/c");
    }

    #[tokio::test]
    async fn an_engine_file_that_cannot_be_used_is_no_engine() {
        let home = tempfile::tempdir().unwrap();
        assert!(connect(home.path()).await.unwrap().is_none());
        std::fs::write(home.path().join("engine.json"), "{").unwrap();
        assert!(connect(home.path()).await.unwrap().is_none());
        std::fs::write(home.path().join("engine.json"), r#"{"port":1}"#).unwrap();
        assert!(connect(home.path()).await.unwrap().is_none());
        std::fs::write(home.path().join("engine.key"), "short").unwrap();
        assert!(connect(home.path()).await.unwrap().is_none());
        std::fs::write(home.path().join("engine.key"), KEY).unwrap();
        assert!(connect(home.path()).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_port_that_is_taken_by_another_program_does_not_get_a_new_engine() {
        let home = tempfile::tempdir().unwrap();
        let taker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taker.local_addr().unwrap().port();
        let file = format!(r#"{{"port":{port}}}"#);
        std::fs::write(home.path().join("engine.json"), file).unwrap();
        std::fs::write(home.path().join("engine.key"), KEY).unwrap();
        let program = home.path().join("none");
        let error = ensure_with(home.path(), &program).await;
        let text = error.err().unwrap().to_string();
        assert!(text.contains("it is not the engine"), "{text}");
        std::fs::write(home.path().join("engine.json"), "{").unwrap();
        assert!(!port_taken(home.path()).await);
    }

    #[tokio::test]
    async fn a_locked_engine_is_allowed_to_finish_starting_before_its_port_is_judged() {
        use std::io::{Read, Write};

        let home = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(
            home.path().join("engine.json"),
            format!(r#"{{"port":{port}}}"#),
        )
        .unwrap();
        std::fs::write(home.path().join("engine.key"), KEY).unwrap();
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(home.path().join("engine.lock"))
            .unwrap();
        lock.lock().unwrap();

        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = done.clone();
        // The engine is still starting: it takes the first request and leaves it unanswered
        // until the client gives up on it; every later request is answered. It ends when told to.
        let server = std::thread::spawn(move || {
            let mut starting = true;
            for mut stream in listener.incoming().flatten() {
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                let mut request = [0; 1024];
                if !stream.read(&mut request).is_ok_and(|size| size > 0) {
                    continue;
                }
                if starting {
                    starting = false;
                    let _ = stream.read(&mut request);
                    continue;
                }
                let body = r#"{"status":"ready"}"#;
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        let program = home.path().join("none");
        let client = ensure_with(home.path(), &program).await.unwrap();
        assert_eq!(client.base, format!("http://127.0.0.1:{port}"));
        drop(lock);
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        drop(std::net::TcpStream::connect(("127.0.0.1", port)).unwrap());
        server.join().unwrap();
    }

    #[tokio::test]
    async fn a_started_program_that_exits_before_readiness_is_reported() {
        let home = tempfile::tempdir().unwrap();
        let exe = std::env::current_exe().unwrap();
        let error = ensure_with(home.path(), &exe).await;
        let text = error.err().unwrap().to_string();
        assert!(text.contains("engine ended"), "{text}");
    }

    #[tokio::test]
    async fn a_program_that_does_not_exist_is_reported() {
        let home = tempfile::tempdir().unwrap();
        let program = home.path().join("none");
        let error = ensure_with(home.path(), &program).await;
        let text = error.err().unwrap().to_string();
        assert!(text.contains("did not start"), "{text}");
    }

    /// An engine that answers every request with `reply` and hangs up.
    fn answering(reply: &'static str) -> Client {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            while let Ok((mut stream, _)) = listener.accept() {
                let mut asked = [0_u8; 1024];
                let _ = stream.read(&mut asked);
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        Client {
            base,
            key: LocalKey(KEY.to_owned()),
        }
    }

    #[tokio::test]
    async fn a_stream_is_opened_or_refused_with_the_code_of_the_problem() {
        let open = answering("HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nhi");
        let body = open.stream("/events", &[]).await.unwrap();
        assert_eq!(body.collect().await.unwrap().to_bytes(), "hi");
        let problem = r#"{"code":"events.expired"}"#;
        let refused = format!(
            "HTTP/1.1 410 Gone\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{problem}",
            problem.len()
        );
        let refused = answering(Box::leak(refused.into_boxed_str()));
        let error = refused.stream("/events", &[]).await.unwrap_err();
        assert_eq!(
            format!("{error:?}"),
            r#"Api { status: 410, code: "events.expired" }"#
        );
        let cut = answering("");
        assert!(matches!(
            cut.stream("/events", &[]).await,
            Err(CliError::NoEngine(_))
        ));
        let gone = Client {
            base: "http://127.0.0.1:1".to_owned(),
            key: LocalKey(KEY.to_owned()),
        };
        assert!(matches!(
            gone.stream("/events", &[]).await,
            Err(CliError::NoEngine(_))
        ));
    }
}
