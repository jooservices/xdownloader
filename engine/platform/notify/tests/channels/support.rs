//! What the tests of the channels stand on: a lane to a local server, a store of secrets and the servers
//! that take the place of Telegram, Slack and a mail server.
use async_trait::async_trait;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use xd_core::control::{Secret, SecretError, Secrets};
use xd_core::lane::{Endpoint, Lane, LaneError, Stream};

/// Secrets by reference; a missing one answers like the store of the system.
#[derive(Default)]
pub struct Vault(pub HashMap<String, Result<String, SecretError>>);

impl Vault {
    pub fn with(entries: &[(&str, &str)]) -> Arc<Self> {
        let map = entries
            .iter()
            .map(|(name, value)| ((*name).to_owned(), Ok((*value).to_owned())))
            .collect();
        Arc::new(Self(map))
    }
}

#[async_trait]
impl Secrets for Vault {
    async fn open(&self, reference: &str) -> Result<Secret, SecretError> {
        let found = self.0.get(reference).cloned();
        found.unwrap_or(Err(SecretError::Missing)).map(Secret)
    }
    async fn put(&self, name: &str, _: Secret) -> Result<String, SecretError> {
        Ok(name.to_owned())
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Ok(())
    }
}

/// What the lane answers to a name.
#[derive(Clone)]
pub enum Names {
    /// The addresses of this computer.
    Local(Vec<IpAddr>),
    /// The other end resolves names.
    Other,
    /// The lane refuses to look it up.
    Fail,
}

/// A lane that opens every connection to the local server `to`, whatever address it is asked for, and keeps what it was asked.
pub struct Local {
    pub to: SocketAddr,
    pub names: Names,
    /// Answers for the first connections; after them the real one.
    pub failing: Mutex<Vec<LaneError>>,
    pub asked: Mutex<Vec<Endpoint>>,
}

impl Local {
    pub fn to(to: SocketAddr) -> Arc<Self> {
        Self::named(to, Names::Local(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]))
    }

    pub fn named(to: SocketAddr, names: Names) -> Arc<Self> {
        Arc::new(Self {
            to,
            names,
            failing: Mutex::default(),
            asked: Mutex::default(),
        })
    }
}

#[async_trait]
impl Lane for Local {
    fn id(&self) -> &str {
        "local"
    }
    async fn lookup(&self, _: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        match self.names.clone() {
            Names::Local(list) => Ok(Some(list)),
            Names::Other => Ok(None),
            Names::Fail => Err(LaneError::Refused),
        }
    }
    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        self.asked.lock().unwrap().push(to.clone());
        if let Some(error) = self.failing.lock().unwrap().pop() {
            return Err(error);
        }
        let stream = TcpStream::connect(self.to)
            .await
            .map_err(|_| LaneError::Refused)?;
        Ok(Box::new(stream))
    }
}

/// A listener on a free port of this computer.
pub async fn listen() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    (listener, address)
}

/// A certificate for `localhost` (DER) and the acceptor of a server that uses it.
pub fn certificate() -> (Vec<u8>, TlsAcceptor) {
    let made = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::from(rustls::pki_types::PrivatePkcs8KeyDer::from(
        made.signing_key.serialize_der(),
    ));
    let config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .unwrap();
    (
        made.cert.der().to_vec(),
        TlsAcceptor::from(Arc::new(config)),
    )
}

/// One request a web server got.
#[derive(Clone, Debug)]
pub struct Got {
    pub path: String,
    pub host: String,
    pub body: String,
}

/// What a web server does with the requests.
#[derive(Clone)]
pub enum Say {
    /// This status and this text.
    Reply(u16, String),
    /// Closes the connection without an answer.
    Hang,
    /// Reads the request and never answers.
    Silent,
    /// An answer with a body that is too big.
    Flood,
}

/// A web server in the place of a chat service. It answers every request the same.
pub struct Web {
    pub address: SocketAddr,
    pub got: Arc<Mutex<Vec<Got>>>,
}

impl Web {
    pub async fn start(say: Say, tls: Option<TlsAcceptor>) -> Self {
        let (listener, address) = listen().await;
        let got = Arc::new(Mutex::new(Vec::new()));
        let seen = got.clone();
        tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let (say, seen, tls) = (say.clone(), seen.clone(), tls.clone());
                tokio::spawn(async move {
                    if let Some(acceptor) = tls {
                        if let Ok(stream) = acceptor.accept(socket).await {
                            exchange(stream, say, seen).await;
                        }
                    } else {
                        exchange(socket, say, seen).await;
                    }
                });
            }
        });
        Self { address, got }
    }

    pub fn first(&self) -> Got {
        self.got.lock().unwrap()[0].clone()
    }
}

/// The request: its path, its host and its body.
async fn request<S: tokio::io::AsyncRead + Unpin>(io: &mut BufReader<S>) -> Option<Got> {
    let (mut length, mut host, mut path) = (0, String::new(), String::new());
    loop {
        let mut line = String::new();
        if io.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        let lower = line.to_ascii_lowercase();
        if path.is_empty() {
            path = line.split(' ').nth(1).unwrap_or_default().to_owned();
        }
        length = lower
            .strip_prefix("content-length:")
            .map_or(length, |v| v.trim().parse().unwrap_or(0));
        host = lower
            .strip_prefix("host:")
            .map_or(host, |v| v.trim().to_owned());
        if line == "\r\n" {
            break;
        }
    }
    let mut body = vec![0; length];
    io.read_exact(&mut body).await.ok()?;
    let body = String::from_utf8(body).ok()?;
    Some(Got { path, host, body })
}

/// The whole answer; `None` for a server that says nothing.
fn text_of(say: &Say) -> Option<String> {
    match say {
        Say::Hang | Say::Silent => None,
        Say::Reply(status, text) => Some(format!(
            "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
            text.len()
        )),
        Say::Flood => Some(format!(
            "HTTP/1.1 200 OK\r\ncontent-length: 200000\r\nconnection: close\r\n\r\n{}",
            "x".repeat(200_000)
        )),
    }
}

async fn exchange<S: tokio::io::AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    say: Say,
    got: Arc<Mutex<Vec<Got>>>,
) {
    let mut io = BufReader::new(stream);
    let Some(seen) = request(&mut io).await else {
        return;
    };
    got.lock().unwrap().push(seen);
    if matches!(say, Say::Silent) {
        std::future::pending::<()>().await;
    }
    if let Some(text) = text_of(&say) {
        let _ = io.get_mut().write_all(text.as_bytes()).await;
        let _ = io.get_mut().shutdown().await;
    }
}

/// What a mail server does, and what it got.
#[derive(Default)]
pub struct Mailbox {
    pub lines: Mutex<Vec<String>>,
    pub mail: Mutex<String>,
}

/// How a mail server behaves: the replies it gives instead of the good ones, by the start of the command.
#[derive(Clone, Default)]
pub struct Quirks {
    pub replies: HashMap<&'static str, &'static str>,
    /// Switch to TLS after STARTTLS.
    pub tls: Option<TlsAcceptor>,
    /// Start with TLS.
    pub implicit: bool,
    /// Never answer the greeting.
    pub silent: bool,
    /// Hang up at once.
    pub close: bool,
    /// Greet with bytes that are no text.
    pub garbage: bool,
}

/// A mail server on this computer.
pub struct Smtp {
    pub address: SocketAddr,
    pub box_: Arc<Mailbox>,
}

impl Smtp {
    pub async fn start(quirks: Quirks) -> Self {
        let (listener, address) = listen().await;
        let box_ = Arc::new(Mailbox::default());
        let mine = box_.clone();
        tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let (quirks, mine) = (quirks.clone(), mine.clone());
                tokio::spawn(async move {
                    match quirks.tls.clone().filter(|_| quirks.implicit) {
                        Some(acceptor) => {
                            if let Ok(stream) = acceptor.accept(socket).await {
                                let _ = talk(stream, quirks, mine).await;
                            }
                        }
                        None => {
                            let _ = talk(socket, quirks, mine).await;
                        }
                    }
                });
            }
        });
        Self { address, box_ }
    }
}

trait Duplex: tokio::io::AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

type Io = BufReader<Box<dyn Duplex>>;

async fn put(io: &mut Io, text: &str) -> Option<()> {
    io.get_mut().write_all(text.as_bytes()).await.ok()
}

/// The data of a mail up to the line with a dot.
async fn data(io: &mut Io) -> Option<String> {
    let mut text = String::new();
    while !text.ends_with("\r\n.\r\n") {
        let mut part = String::new();
        io.read_line(&mut part).await.ok()?;
        text.push_str(&part);
    }
    Some(text)
}

/// The greeting; `None` when the server is made to hang up, and no end when it is made to stay silent.
async fn greet(io: &mut Io, quirks: &Quirks) -> Option<()> {
    if quirks.close {
        return None;
    }
    if quirks.silent {
        return std::future::pending().await;
    }
    if quirks.garbage {
        io.get_mut().write_all(&[0xff, 0xfe, b'\n']).await.ok()?;
        return Some(());
    }
    let first = quirks.replies.get("greeting").copied();
    put(io, first.unwrap_or("220 hello\r\n")).await
}

/// What a good server says to the commands that need no more.
fn canned(word: &str) -> &'static str {
    match word {
        "EHLO" => "250-hello\r\n250 AUTH PLAIN\r\n",
        _ => "250 ok\r\n",
    }
}

/// Agrees to TLS and goes on over it.
async fn switch(io: &mut Io, quirks: &Quirks) -> Option<()> {
    put(io, "220 go on\r\n").await?;
    let acceptor = quirks.tls.clone()?;
    let (stub, _) = tokio::io::duplex(1);
    let plain = std::mem::replace(io, BufReader::new(Box::new(stub)));
    let secured = acceptor.accept(plain.into_inner()).await.ok()?;
    *io = BufReader::new(Box::new(secured));
    Some(())
}

async fn take_mail(io: &mut Io, mine: &Mailbox) -> Option<()> {
    put(io, "354 go on\r\n").await?;
    *mine.mail.lock().unwrap() = data(io).await?;
    put(io, "250 queued\r\n").await
}

/// The answer to one command. `Some(true)` goes on, `Some(false)` is the end, `None` a broken connection.
async fn handle(io: &mut Io, line: &str, quirks: &Quirks, mine: &Mailbox) -> Option<bool> {
    let word = line.split(' ').next().unwrap_or_default();
    let said = quirks.replies.get(word).copied();
    match (word, said) {
        (_, Some(text)) => put(io, text).await?,
        ("STARTTLS", None) => switch(io, quirks).await?,
        ("DATA", None) => take_mail(io, mine).await?,
        ("QUIT", None) => {
            put(io, "221 bye\r\n").await?;
            return Some(false);
        }
        _ => put(io, canned(word)).await?,
    }
    Some(true)
}

/// One conversation. `None` ends it, because the client is gone.
async fn talk<S: Duplex + 'static>(stream: S, quirks: Quirks, mine: Arc<Mailbox>) -> Option<()> {
    let mut io: Io = BufReader::new(Box::new(stream));
    greet(&mut io, &quirks).await?;
    loop {
        let mut line = String::new();
        if io.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        let line = line.trim_end().to_owned();
        mine.lines.lock().unwrap().push(line.clone());
        if !handle(&mut io, &line, &quirks, &mine).await? {
            return Some(());
        }
    }
}
