//! The pieces that the tests of webhooks share: a receiver, a vault, a core that does nothing and
//! a world with a database.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xd_api_kit::ApiState;
use xd_core::control::{
    ControlError, Desired, Downloads, Events, Failure, New, Page, Patch, Query, Secret,
    SecretError, Secrets, Snapshot,
};
use xd_core::files::Removal;
use xd_core::lane::{Lane, Lanes};
use xd_feature_automation::{Sender, prepare};
use xd_net_kit::Client;
use xd_store_kit::Pool;
use xd_test_kit::TcpLane;

/// One message that the receiver got.
#[derive(Clone, Debug)]
pub struct Got {
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Got {
    pub fn header(&self, name: &str) -> String {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .unwrap_or_default()
    }
}

/// A server of the test: it keeps what it got and answers with `status`, drops the connection
/// while it is down, or never answers.
pub struct Receiver {
    pub port: u16,
    pub got: Arc<Mutex<Vec<Got>>>,
    pub down: Arc<AtomicBool>,
    pub silent: Arc<AtomicBool>,
    pub status: Arc<AtomicU16>,
}

async fn read_message(stream: &mut tokio::net::TcpStream) -> Option<Got> {
    let mut data = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let end = data.windows(4).position(|window| window == b"\r\n\r\n");
        if let Some(end) = end {
            let head = String::from_utf8_lossy(&data[..end]).into_owned();
            let headers: Vec<(String, String)> = head
                .split("\r\n")
                .skip(1)
                .filter_map(|line| line.split_once(':'))
                .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
                .collect();
            let length = headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.parse::<usize>().ok())
                .unwrap_or(0);
            if data.len() >= end + 4 + length {
                let body = data[end + 4..end + 4 + length].to_vec();
                return Some(Got { headers, body });
            }
        }
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        data.extend_from_slice(&chunk[..read]);
    }
}

impl Receiver {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let receiver = Self {
            port: listener.local_addr().expect("address").port(),
            got: Arc::default(),
            down: Arc::default(),
            silent: Arc::default(),
            status: Arc::new(AtomicU16::new(200)),
        };
        let (got, down, silent, status) = (
            Arc::clone(&receiver.got),
            Arc::clone(&receiver.down),
            Arc::clone(&receiver.silent),
            Arc::clone(&receiver.status),
        );
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.expect("accept");
                if down.load(Ordering::SeqCst) {
                    continue;
                }
                let Some(message) = read_message(&mut stream).await else {
                    continue;
                };
                got.lock().unwrap().push(message);
                if silent.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                    continue;
                }
                let reply = format!(
                    "HTTP/1.1 {} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    status.load(Ordering::SeqCst)
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            }
        });
        receiver
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/hook", self.port)
    }

    pub fn count(&self) -> usize {
        self.got.lock().unwrap().len()
    }

    pub fn last(&self) -> Got {
        self.got.lock().unwrap().last().cloned().expect("a message")
    }
}

/// A store of secrets in memory; `fail` makes every call fail with that error.
#[derive(Default)]
pub struct Vault {
    pub items: Mutex<HashMap<String, String>>,
    pub fail: Mutex<Option<SecretError>>,
}

impl Vault {
    fn refused(&self) -> Result<(), SecretError> {
        self.fail.lock().unwrap().map_or(Ok(()), Err)
    }

    pub fn value(&self, name: &str) -> Option<String> {
        self.items.lock().unwrap().get(name).cloned()
    }
}

#[async_trait]
impl Secrets for Vault {
    async fn open(&self, reference: &str) -> Result<Secret, SecretError> {
        self.refused()?;
        self.value(reference)
            .map(Secret)
            .ok_or(SecretError::Missing)
    }
    async fn put(&self, name: &str, secret: Secret) -> Result<String, SecretError> {
        self.refused()?;
        self.items.lock().unwrap().insert(name.to_owned(), secret.0);
        Ok(name.to_owned())
    }
    async fn remove(&self, reference: &str) -> Result<(), SecretError> {
        self.items.lock().unwrap().remove(reference);
        Ok(())
    }
}

/// The lanes that are allowed now.
pub struct Allowed(pub Vec<Arc<dyn Lane>>);

#[async_trait]
impl Lanes for Allowed {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        self.0.clone()
    }
    async fn changed(&self) {
        std::future::pending::<()>().await;
    }
}

/// A core without downloads.
pub struct Nothing;

#[async_trait]
impl Downloads for Nothing {
    async fn add(&self, _x: New) -> Result<String, ControlError> {
        Err(ControlError::NotFound)
    }
    async fn set(&self, _x: &str, _y: Desired, _z: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn hold(&self, _x: &str, _y: Failure) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn clear(&self, _x: &str, _y: &str) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn patch(&self, _x: &str, _y: Patch, _z: Option<u64>) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn remove(
        &self,
        _x: &str,
        _y: Option<Removal>,
        _z: Option<u64>,
    ) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }
    async fn get(&self, _x: &str) -> Option<Snapshot> {
        None
    }
    async fn list(&self, _x: Query) -> Page {
        Page {
            items: Vec::new(),
            next: None,
        }
    }
}

/// A database in a temporary folder, a vault and a sender over plain TCP.
pub struct World {
    pub _dir: TempDir,
    pub pool: Pool,
    pub vault: Arc<Vault>,
    pub sender: Arc<Sender>,
    pub api: ApiState,
}

pub async fn world_with(lanes: Vec<Arc<dyn Lane>>) -> World {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    xd_store_kit::prepare(&pool).await.unwrap();
    prepare(&pool).await.unwrap();
    let vault = Arc::new(Vault::default());
    let sender = Arc::new(Sender::new(
        vault.clone(),
        Arc::new(Allowed(lanes)),
        Client::system(),
    ));
    let (events, _) = tokio::sync::broadcast::channel(4);
    let api = ApiState {
        downloads: Arc::new(Nothing),
        pool: pool.clone(),
        events: Events(events),
    };
    World {
        _dir: dir,
        pool,
        vault,
        sender,
        api,
    }
}

pub async fn world() -> World {
    world_with(vec![Arc::new(TcpLane)]).await
}

/// One call through the real router, with the local admin as the actor.
pub async fn call(
    world: &World,
    method: axum::http::Method,
    uri: &str,
    body: Option<&str>,
) -> (u16, serde_json::Value) {
    call_as(world, method, uri, body, None).await
}

/// One call through the real router; `actor` is the local admin when left out.
pub async fn call_as(
    world: &World,
    method: axum::http::Method,
    uri: &str,
    body: Option<&str>,
    actor: Option<xd_api_kit::Actor>,
) -> (u16, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let routes = xd_feature_automation::webhook_routes(world.sender.clone());
    let (router, _) = xd_api_kit::assemble_guarded(vec![routes], world.api.clone());
    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(format!("/api/v1{uri}"))
        .body(axum::body::Body::from(body.unwrap_or_default().to_owned()))
        .unwrap();
    if let Some(actor) = actor {
        request.extensions_mut().insert(actor);
    }
    let answer = router.oneshot(request).await.unwrap();
    let status = answer.status().as_u16();
    let bytes = answer.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}
