//! A lane to loopback, a secret store of one value and a server that speaks HTTP for the tests.
use async_trait::async_trait;
use std::{
    io,
    net::{IpAddr, Ipv4Addr},
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};
use tokio_rustls::TlsAcceptor;
use xd_core::{
    control::{Secret, SecretError, Secrets},
    lane::{Endpoint, Lane, LaneError, Stream},
};

/// Reaches every name through loopback. `answer` is what a lookup returns.
pub struct Loopback {
    pub answer: Option<Vec<IpAddr>>,
}

impl Loopback {
    pub fn new() -> Arc<Self> {
        Arc::new(Self { answer: None })
    }

    pub fn resolving(address: IpAddr) -> Arc<Self> {
        Arc::new(Self {
            answer: Some(vec![address]),
        })
    }
}

#[async_trait]
impl Lane for Loopback {
    fn id(&self) -> &str {
        "loopback"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(self.answer.clone())
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        let host = if to.host == "localhost" {
            "127.0.0.1"
        } else {
            &to.host
        };
        TcpStream::connect((host, to.port))
            .await
            .map(|stream| Box::new(stream) as Box<dyn Stream>)
            .map_err(|_| LaneError::Refused)
    }
}

/// Holds one value under the reference `key`.
pub struct Keys(pub String);

#[async_trait]
impl Secrets for Keys {
    async fn open(&self, reference: &str) -> Result<Secret, SecretError> {
        if reference == "key" {
            Ok(Secret(self.0.clone()))
        } else {
            Err(SecretError::Missing)
        }
    }

    async fn put(&self, _name: &str, _secret: Secret) -> Result<String, SecretError> {
        Err(SecretError::Denied)
    }

    async fn remove(&self, _reference: &str) -> Result<(), SecretError> {
        Err(SecretError::Denied)
    }
}

pub fn keys(value: &str) -> Arc<Keys> {
    Arc::new(Keys(value.to_owned()))
}

/// What the server does with a request.
#[derive(Clone)]
pub enum Reply {
    Json(u16, String),
    /// Reads the request and never answers.
    Silent,
    /// Closes the connection after the request.
    Close,
    /// Promises a long body, sends a few bytes and closes.
    Cut,
}

/// One request as the server saw it.
pub struct Seen {
    pub head: String,
    pub body: String,
}

pub struct Server {
    pub port: u16,
    pub seen: Arc<Mutex<Vec<Seen>>>,
    pub certificate: Option<Vec<u8>>,
    task: JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    pub async fn plain(reply: Reply) -> Self {
        Self::start(reply, None).await
    }

    pub async fn tls(reply: Reply) -> Self {
        let made = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])
            .expect("make a certificate");
        let der = made.cert.der().to_vec();
        let key = rustls::pki_types::PrivateKeyDer::from(
            rustls::pki_types::PrivatePkcs8KeyDer::from(made.signing_key.serialize_der()),
        );
        let config = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![made.cert.der().clone()], key)
            .expect("use the certificate");
        let mut server = Self::start(reply, Some(TlsAcceptor::from(Arc::new(config)))).await;
        server.certificate = Some(der);
        server
    }

    async fn start(reply: Reply, acceptor: Option<TlsAcceptor>) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind loopback");
        let port = listener.local_addr().expect("address").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let task = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.expect("accept");
                tokio::spawn(connection(
                    stream,
                    acceptor.clone(),
                    reply.clone(),
                    Arc::clone(&log),
                ));
            }
        });
        Self {
            port,
            seen,
            certificate: None,
            task,
        }
    }

    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    pub fn secure_address(&self) -> String {
        format!("https://localhost:{}/v1", self.port)
    }

    pub fn only(&self) -> (String, serde_json::Value) {
        let seen = self.seen.lock().expect("log");
        assert_eq!(seen.len(), 1);
        let body = serde_json::from_str(&seen[0].body).unwrap_or_default();
        (seen[0].head.to_lowercase(), body)
    }
}

async fn connection(
    stream: TcpStream,
    acceptor: Option<TlsAcceptor>,
    reply: Reply,
    log: Arc<Mutex<Vec<Seen>>>,
) {
    // A client that leaves early or does not trust the certificate is no error of the test.
    let _ = match acceptor {
        Some(acceptor) => match acceptor.accept(stream).await {
            Ok(mut secured) => serve(&mut secured, reply, &log).await,
            Err(error) => Err(error),
        },
        None => {
            let mut plain = stream;
            serve(&mut plain, reply, &log).await
        }
    };
}

async fn serve<S>(io: &mut S, reply: Reply, log: &Mutex<Vec<Seen>>) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let seen = read_request(io).await?;
    log.lock().expect("log").push(seen);
    match reply {
        Reply::Json(status, body) => {
            let text = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            io.write_all(text.as_bytes()).await?;
            io.flush().await
        }
        Reply::Silent => std::future::pending().await,
        Reply::Close => Ok(()),
        Reply::Cut => {
            io.write_all(b"HTTP/1.1 200 X\r\ncontent-length: 100\r\n\r\nabc")
                .await?;
            io.flush().await
        }
    }
}

async fn read_request<S>(io: &mut S) -> io::Result<Seen>
where
    S: AsyncRead + Unpin,
{
    let mut data = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let n = io.read(&mut chunk).await?;
        data.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&data).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| {
                    line.to_lowercase()
                        .strip_prefix("content-length: ")?
                        .parse()
                        .ok()
                })
                .unwrap_or(0_usize);
            if body.len() >= length || n == 0 {
                return Ok(Seen {
                    head: head.to_owned(),
                    body: body.to_owned(),
                });
            }
        } else if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
}
