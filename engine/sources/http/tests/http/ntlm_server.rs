//! A server that signs a connection in with NTLM and really checks the answer: the server side of
//! `sspi::Ntlm` verifies the NTLMv2 proof of the password, so a wrong password is refused for the
//! reason a real server has.
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use http_body_util::Full;
use hyper::{
    Request, Response,
    body::Incoming,
    header::{AUTHORIZATION, CONNECTION, CONTENT_RANGE, HeaderValue, LOCATION, RANGE},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use sspi::{
    AuthIdentity, BufferType, CredentialUse, DataRepresentation, Ntlm, SecurityBuffer,
    ServerRequestFlags, Sspi, SspiImpl, Username,
};
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use tokio::net::TcpListener;

pub const USER: &str = "alice";
pub const DOMAIN: &str = "XDL";
pub const PASSWORD: &str = "Passw0rd!x1";
pub const WRONG: &str = "Wr0ngPass!9";
pub const PATH: &str = "/ntlm/secret.bin";
pub const SIZE: u64 = 1000;

/// The file: byte `i` is `i % 251`.
pub fn content() -> Vec<u8> {
    (0..SIZE)
        .map(|i| u8::try_from(i % 251).unwrap_or_default())
        .collect()
}

/// What the server offers and does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// `401 NTLM`, then the three steps.
    Ntlm,
    /// `401 Basic`: no NTLM at all.
    Basic,
    /// `401 Negotiate, NTLM` at the start; the sign-in that follows is NTLM.
    WithNegotiate,
    /// The challenge answer closes the connection, once: the client cannot send step 2.
    CloseAfterChallenge,
    /// Step 1 is answered with `401 NTLM` and no challenge.
    NoChallenge,
    /// Step 1 is answered with a challenge that is not base64.
    GarbageChallenge,
    /// Step 1 is answered with the file itself.
    OpenAfterNegotiate,
}

/// What one request was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    /// No `Authorization` header.
    Plain,
    /// `Authorization: NTLM` with a negotiate message.
    Negotiate,
    /// `Authorization: NTLM` with an authenticate message; whether the proof was right.
    Authenticate(bool),
    /// Another `Authorization` header.
    Other(String),
}

/// One request the server has received.
#[derive(Clone, Debug)]
pub struct Entry {
    pub connection: usize,
    pub seen: Seen,
    pub path: String,
    pub range: Option<String>,
    /// The value of the header `Connection`, when there was one.
    pub header: Option<String>,
}

pub struct NtlmServer {
    pub url: String,
    pub entries: Arc<Mutex<Vec<Entry>>>,
    pub connections: Arc<AtomicUsize>,
}

struct Shared {
    mode: Mode,
    user: &'static str,
    password: &'static str,
    entries: Arc<Mutex<Vec<Entry>>>,
    close_once: AtomicBool,
}

/// What the server knows about one connection.
struct Conn {
    id: usize,
    context: Option<(Ntlm, <Ntlm as SspiImpl>::CredentialsHandle)>,
    signed_in: bool,
}

impl NtlmServer {
    pub async fn start() -> Self {
        Self::with_mode(Mode::Ntlm).await
    }

    pub async fn with_mode(mode: Mode) -> Self {
        Self::accepting(mode, USER, PASSWORD).await
    }

    /// A server whose account has this password.
    pub async fn accepting(mode: Mode, user: &'static str, password: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let entries = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let shared = Arc::new(Shared {
            mode,
            user,
            password,
            entries: Arc::clone(&entries),
            close_once: AtomicBool::new(mode == Mode::CloseAfterChallenge),
        });
        let count = Arc::clone(&connections);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let id = count.fetch_add(1, Ordering::SeqCst);
                let conn = Arc::new(Mutex::new(Conn {
                    id,
                    context: None,
                    signed_in: false,
                }));
                let shared = Arc::clone(&shared);
                let service = service_fn(move |request| {
                    let answer = answer(&shared, &conn, &request);
                    async move { answer }
                });
                tokio::spawn(http1::Builder::new().serve_connection(TokioIo::new(stream), service));
            }
        });
        Self {
            url,
            entries,
            connections,
        }
    }

    pub fn link(&self) -> String {
        format!("{}{PATH}", self.url)
    }

    pub fn seen(&self) -> Vec<Entry> {
        self.entries.lock().unwrap().clone()
    }

    /// How many requests were of this kind.
    pub fn count(&self, wanted: impl Fn(&Seen) -> bool) -> usize {
        self.seen().iter().filter(|e| wanted(&e.seen)).count()
    }

    pub fn negotiates(&self) -> usize {
        self.count(|seen| *seen == Seen::Negotiate)
    }

    pub fn authenticates(&self) -> usize {
        self.count(|seen| matches!(seen, Seen::Authenticate(_)))
    }
}

fn answer(
    shared: &Shared,
    conn: &Mutex<Conn>,
    request: &Request<Incoming>,
) -> Result<Response<Full<Bytes>>, io::Error> {
    let mut conn = conn.lock().unwrap();
    let header = |name| {
        request
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let authorization = header(AUTHORIZATION);
    let range = header(RANGE);
    if request.uri().path() == "/start" {
        record(shared, &conn, request, Seen::Plain, header(CONNECTION));
        return Ok(redirect(PATH));
    }
    let (seen, reply) = match authorization.as_deref() {
        None => (Seen::Plain, unauthorized(shared, &conn)),
        Some(value) => match value.strip_prefix("NTLM ") {
            Some(token) => step(shared, &mut conn, token),
            None => (Seen::Other(value.to_owned()), unauthorized(shared, &conn)),
        },
    };
    record(shared, &conn, request, seen, header(CONNECTION));
    Ok(reply.unwrap_or_else(|| file(range.as_deref())))
}

fn record(
    shared: &Shared,
    conn: &Conn,
    request: &Request<Incoming>,
    seen: Seen,
    header: Option<String>,
) {
    let range = request
        .headers()
        .get(RANGE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    shared.entries.lock().unwrap().push(Entry {
        connection: conn.id,
        seen,
        path: request.uri().path().to_owned(),
        range,
        header,
    });
}

/// The answer to a request that asks for a sign-in; `None` means the file is served.
type Reply = Option<Response<Full<Bytes>>>;

fn step(shared: &Shared, conn: &mut Conn, token: &str) -> (Seen, Reply) {
    let bytes = STANDARD.decode(token).unwrap_or_default();
    if conn.context.is_none() {
        return negotiate(shared, conn, &bytes);
    }
    let accepted = names_match(shared, &bytes) && proof_is_right(conn, &bytes);
    if accepted {
        conn.signed_in = true;
        return (Seen::Authenticate(true), None);
    }
    (Seen::Authenticate(false), Some(refusal()))
}

/// The account the client names in its message is the account of the server.
fn names_match(shared: &Shared, message: &[u8]) -> bool {
    // AUTHENTICATE_MESSAGE: domain name at byte 28, user name at byte 36 (length, capacity, offset).
    let field = |at: usize| -> Option<String> {
        let length = usize::from(u16::from_le_bytes(
            message.get(at..at + 2)?.try_into().ok()?,
        ));
        let offset = usize::try_from(u32::from_le_bytes(
            message.get(at + 4..at + 8)?.try_into().ok()?,
        ))
        .ok()?;
        let units: Vec<u16> = message
            .get(offset..offset + length)?
            .chunks(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16(&units).ok()
    };
    field(28).is_some_and(|domain| domain.eq_ignore_ascii_case(DOMAIN))
        && field(36).is_some_and(|user| user.eq_ignore_ascii_case(shared.user))
}

/// The server side of `sspi` computes the NTLMv2 answer again from the password it knows and
/// compares it with the one in the message.
fn proof_is_right(conn: &mut Conn, message: &[u8]) -> bool {
    accept(conn, message).is_ok()
        && conn
            .context
            .as_mut()
            .is_some_and(|(ntlm, _)| ntlm.complete_auth_token(&mut []).is_ok())
}

fn negotiate(shared: &Shared, conn: &mut Conn, message: &[u8]) -> (Seen, Reply) {
    let seen = Seen::Negotiate;
    match shared.mode {
        Mode::Basic => return (seen, unauthorized(shared, conn)),
        Mode::NoChallenge => return (seen, Some(challenge_reply("NTLM"))),
        Mode::GarbageChallenge => return (seen, Some(challenge_reply("NTLM ***"))),
        Mode::OpenAfterNegotiate => return (seen, None),
        Mode::Ntlm | Mode::WithNegotiate | Mode::CloseAfterChallenge => {}
    }
    let mut context = server_context(shared);
    let challenge = accept_with(&mut context, message).unwrap_or_default();
    conn.context = Some(context);
    let mut reply = challenge_reply(&format!("NTLM {}", STANDARD.encode(challenge)));
    if shared.close_once.swap(false, Ordering::SeqCst) {
        reply
            .headers_mut()
            .insert(CONNECTION, HeaderValue::from_static("close"));
    }
    (seen, Some(reply))
}

fn server_context(shared: &Shared) -> (Ntlm, <Ntlm as SspiImpl>::CredentialsHandle) {
    let identity = AuthIdentity {
        username: Username::new(shared.user, Some(DOMAIN)).unwrap(),
        password: shared.password.to_owned().into(),
    };
    let mut ntlm = Ntlm::new();
    let credentials = ntlm
        .acquire_credentials_handle()
        .with_credential_use(CredentialUse::Inbound)
        .with_auth_data(&identity)
        .execute(&mut ntlm)
        .unwrap()
        .credentials_handle;
    (ntlm, credentials)
}

fn accept(conn: &mut Conn, message: &[u8]) -> Result<Vec<u8>, sspi::Error> {
    let context = conn.context.as_mut().expect("a challenge was sent");
    accept_with(context, message)
}

fn accept_with(
    context: &mut (Ntlm, <Ntlm as SspiImpl>::CredentialsHandle),
    message: &[u8],
) -> Result<Vec<u8>, sspi::Error> {
    let (ntlm, credentials) = context;
    let mut input = [SecurityBuffer::new(message.to_vec(), BufferType::Token)];
    let mut output = [SecurityBuffer::new(Vec::new(), BufferType::Token)];
    let builder = ntlm
        .accept_security_context()
        .with_credentials_handle(credentials)
        .with_context_requirements(ServerRequestFlags::empty())
        .with_target_data_representation(DataRepresentation::Native)
        .with_input(&mut input)
        .with_output(&mut output);
    ntlm.accept_security_context_impl(builder)?
        .resolve_to_result()?;
    Ok(std::mem::take(&mut output[0].buffer))
}

/// Asks for a sign-in, unless this connection has signed in.
fn unauthorized(shared: &Shared, conn: &Conn) -> Reply {
    if conn.signed_in {
        return None;
    }
    let scheme = match shared.mode {
        Mode::Basic => "Basic realm=\"xdl\"",
        Mode::WithNegotiate => "Negotiate, NTLM",
        _ => "NTLM",
    };
    Some(challenge_reply(scheme))
}

pub fn challenge_reply(value: &str) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from_static(b"sign in")));
    *response.status_mut() = hyper::StatusCode::UNAUTHORIZED;
    response
        .headers_mut()
        .insert("www-authenticate", HeaderValue::from_str(value).unwrap());
    response
}

/// A refused proof: `401` without a new challenge.
fn refusal() -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from_static(b"refused")));
    *response.status_mut() = hyper::StatusCode::UNAUTHORIZED;
    response
        .headers_mut()
        .insert("www-authenticate", HeaderValue::from_static("NTLM"));
    response
}

pub fn redirect(to: &str) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = hyper::StatusCode::FOUND;
    response
        .headers_mut()
        .insert(LOCATION, HeaderValue::from_str(to).unwrap());
    response
}

/// The file, or the part that `Range: bytes=a-b` asks for.
pub fn file(range: Option<&str>) -> Response<Full<Bytes>> {
    let all = content();
    let span = range
        .and_then(|value| value.strip_prefix("bytes="))
        .and_then(|value| value.split_once('-'))
        .and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)));
    let mut response = Response::new(Full::new(Bytes::new()));
    let Some((first, last)) = span else {
        *response.body_mut() = Full::new(Bytes::from(all));
        return response;
    };
    let last = last.min(all.len() - 1);
    *response.status_mut() = hyper::StatusCode::PARTIAL_CONTENT;
    response.headers_mut().insert(
        CONTENT_RANGE,
        HeaderValue::from_str(&format!("bytes {first}-{last}/{SIZE}")).unwrap(),
    );
    *response.body_mut() = Full::new(Bytes::copy_from_slice(&all[first..=last]));
    response
}
