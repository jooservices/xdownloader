//! A small server that answers with the bytes a test gives it, and the helpers every test uses.
use async_trait::async_trait;
use std::{
    collections::BTreeMap,
    net::IpAddr,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};
use xd_core::{
    control::{Secret, SecretError, Secrets},
    lane::{Endpoint, Lane, LaneError, Stream},
    source::Request,
};
use xd_source_s3::S3;

/// Opens a plain connection to the endpoint it is given.
pub struct TcpLane;

#[async_trait]
impl Lane for TcpLane {
    fn id(&self) -> &str {
        "tcp"
    }

    async fn lookup(&self, _: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        let stream = TcpStream::connect((to.host.as_str(), to.port)).await;
        Ok(Box::new(stream.map_err(|_| LaneError::Refused)?))
    }
}

/// Connects to one local port, whatever the name is.
pub struct FixedLane(pub u16);

#[async_trait]
impl Lane for FixedLane {
    fn id(&self) -> &str {
        "fixed"
    }

    async fn lookup(&self, _: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, _: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        let stream = TcpStream::connect(("127.0.0.1", self.0)).await;
        Ok(Box::new(stream.map_err(|_| LaneError::Refused)?))
    }
}

/// A lane whose every connection is refused.
pub struct RefusedLane;

#[async_trait]
impl Lane for RefusedLane {
    fn id(&self) -> &str {
        "refused"
    }

    async fn lookup(&self, _: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, _: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Refused)
    }
}

/// A lane with no way out.
pub struct DeadLane;

#[async_trait]
impl Lane for DeadLane {
    fn id(&self) -> &str {
        "dead"
    }

    async fn lookup(&self, _: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, _: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Unreachable)
    }
}

/// Gives one answer for every reference.
pub struct Vault(pub Result<&'static str, SecretError>);

#[async_trait]
impl Secrets for Vault {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        self.0.map(|text| Secret(text.to_owned()))
    }

    async fn put(&self, name: &str, _: Secret) -> Result<String, SecretError> {
        Ok(name.to_owned())
    }

    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Ok(())
    }
}

/// The key of the examples of Amazon.
pub const CREDENTIAL: &str = "AKIAIOSFODNN7EXAMPLE:wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";

/// 2013-05-24 00:00:00 UTC, the time of the examples of Amazon.
pub fn example_time() -> i64 {
    1_369_353_600
}

pub fn source(credential: Result<&'static str, SecretError>) -> S3 {
    S3::new(Arc::new(Vault(credential))).with_clock(example_time)
}

/// One answer: status, headers and body.
pub fn reply(status: u16, headers: &[(&str, &str)], body: &str) -> Vec<u8> {
    let mut head = format!("HTTP/1.1 {status} Fake\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ));
    head.into_bytes()
}

/// Answers the k-th connection with the k-th script; the last script repeats. An empty script
/// closes the connection without an answer.
pub struct Mini {
    pub port: u16,
    pub heads: Arc<Mutex<Vec<String>>>,
    task: JoinHandle<()>,
}

impl Mini {
    pub async fn start(scripts: Vec<Vec<u8>>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        let heads = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&heads);
        let task = tokio::spawn(async move {
            let mut count = 0;
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let script = scripts[count.min(scripts.len() - 1)].clone();
                count += 1;
                let seen = Arc::clone(&seen);
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut chunk = [0_u8; 512];
                    while !head.windows(4).any(|part| part == b"\r\n\r\n") {
                        match stream.read(&mut chunk).await {
                            Ok(read) if read > 0 => head.extend_from_slice(&chunk[..read]),
                            _ => break,
                        }
                    }
                    seen.lock()
                        .expect("heads")
                        .push(String::from_utf8_lossy(&head).into_owned());
                    let _ = stream.write_all(&script).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { port, heads, task }
    }

    /// The request of a test: the link, the remote that points at this server, and a credential.
    pub fn request(&self, link: &str, credential: bool) -> Request {
        let remote = serde_json::json!({
            "endpoint": format!("http://127.0.0.1:{}", self.port),
            "region": "us-east-1",
            "bucket": "examplebucket",
        });
        let mut options = BTreeMap::new();
        options.insert("remote".to_owned(), remote);
        Request {
            link: link.to_owned(),
            credential: credential.then(|| "ref".to_owned()),
            options,
            ..Request::default()
        }
    }

    /// The first line of the k-th request and its header named `name`, lowercased.
    pub fn header(&self, index: usize, name: &str) -> Option<String> {
        let heads = self.heads.lock().expect("heads");
        let prefix = format!("{name}:");
        heads[index]
            .lines()
            .find(|line| line.to_ascii_lowercase().starts_with(&prefix))
            .map(|line| line[prefix.len()..].trim().to_owned())
    }

    pub fn first_line(&self, index: usize) -> String {
        let heads = self.heads.lock().expect("heads");
        heads[index].lines().next().unwrap_or_default().to_owned()
    }
}

impl Drop for Mini {
    fn drop(&mut self) {
        self.task.abort();
    }
}
