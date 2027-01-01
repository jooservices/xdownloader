//! Keys made while the tests run, a fake download and a small server for the signed site rules.
//! No key, public key or fingerprint is stored anywhere: every run makes its own.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use xd_core::control::Failure;
use xd_feature_capture::app::rules::{Fetch, RuleBook, Updater};
use xd_feature_capture::domain::policy::{CaptureRule, parse_timestamp};
use xd_store_kit::Pool;

/// The address the fake download answers to.
pub const URL: &str = "https://rules.test/rules.json";
/// The clock of the tests.
pub const NOW: &str = "2027-01-02T00:00:00Z";
/// A date far after the clock.
pub const LATER: &str = "2027-06-01T00:00:00Z";

pub fn now_ms() -> i64 {
    parse_timestamp(NOW).unwrap()
}

/// A minisign Ed25519 key pair; `key` is the text of the `.pub` file, `id` how minisign shows the key id.
pub struct Pair {
    pair: minisign::KeyPair,
    pub key: String,
    pub id: String,
}

fn hex_id(pair: &minisign::KeyPair) -> String {
    let mut id = pair.pk.keynum().to_vec();
    id.reverse();
    id.iter().map(|byte| format!("{byte:02X}")).collect()
}

pub fn pair() -> Pair {
    let pair =
        minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519).unwrap();
    let key = pair.pk.to_box().unwrap().into_string();
    let id = hex_id(&pair);
    Pair { pair, key, id }
}

/// A key pair of the post-quantum kind; it verifies with the same call.
pub fn slh_pair() -> Pair {
    let pair =
        minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::SlhDsa).unwrap();
    let key = pair.pk.to_box().unwrap().into_string();
    let id = hex_id(&pair);
    Pair { pair, key, id }
}

impl Pair {
    /// The signature text of `body` with this trusted comment.
    pub fn sign_with(&self, body: &[u8], comment: &str) -> String {
        minisign::sign(
            Some(&self.pair.pk),
            &self.pair.sk,
            body,
            Some(comment),
            Some("untrusted"),
        )
        .unwrap()
        .into_string()
    }

    /// The signature text with the comment `rules sequence N`.
    pub fn sign(&self, body: &[u8], sequence: u64) -> String {
        self.sign_with(body, &format!("rules sequence {sequence}"))
    }
}

pub fn rule(site: &str) -> Value {
    json!({"site": site, "types": ["xyz"], "min_bytes": 0, "take_inline": true})
}

/// The bytes of a rule file.
pub fn file(sequence: u64, expires: &str, revoked: &[&str], rules: &[Value]) -> Vec<u8> {
    json!({"sequence": sequence, "expires": expires, "revoked_keys": revoked, "rules": rules})
        .to_string()
        .into_bytes()
}

/// A good file of `sequence` with one rule for the site `s<sequence>.test`.
pub fn plain(sequence: u64) -> Vec<u8> {
    file(sequence, LATER, &[], &[rule(&format!("s{sequence}.test"))])
}

pub fn sites(book: &RuleBook) -> Vec<String> {
    book.rules()
        .iter()
        .map(|r: &CaptureRule| r.site.clone())
        .collect()
}

/// A download that answers from a table and counts what it was asked.
#[derive(Default)]
pub struct Mem {
    answers: Mutex<HashMap<String, Result<Bytes, Failure>>>,
    pub asked: Mutex<Vec<String>>,
    pub entered: Notify,
    hold: Mutex<bool>,
    pub count: AtomicUsize,
}

impl Mem {
    pub fn publish(&self, body: &[u8], signature: &str) {
        let mut answers = self.answers.lock().unwrap();
        answers.insert(URL.into(), Ok(Bytes::from(body.to_vec())));
        answers.insert(
            format!("{URL}.minisig"),
            Ok(Bytes::from(signature.to_owned())),
        );
    }

    pub fn break_down(&self) {
        let mut answers = self.answers.lock().unwrap();
        for url in [URL.to_owned(), format!("{URL}.minisig")] {
            answers.insert(url, Err(Failure::new("rules.unavailable")));
        }
    }

    /// From now on a request never gets its answer.
    pub fn hold(&self) {
        *self.hold.lock().unwrap() = true;
    }

    pub fn requests(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

#[async_trait]
impl Fetch for Mem {
    async fn get(&self, url: &str) -> Result<Bytes, Failure> {
        self.asked.lock().unwrap().push(url.to_owned());
        self.count.fetch_add(1, Ordering::SeqCst);
        if *self.hold.lock().unwrap() {
            self.entered.notify_one();
            std::future::pending::<()>().await;
        }
        self.answers
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .unwrap_or_else(|| Err(Failure::new("rules.unavailable")))
    }
}

pub fn updater(
    pool: &Pool,
    book: &Arc<RuleBook>,
    fetch: Arc<dyn Fetch>,
    keys: &[&Pair],
) -> Updater {
    updater_at(pool, book, fetch, keys, URL, now_ms())
}

pub fn updater_at(
    pool: &Pool,
    book: &Arc<RuleBook>,
    fetch: Arc<dyn Fetch>,
    keys: &[&Pair],
    url: &str,
    at: i64,
) -> Updater {
    Updater::new(
        pool.clone(),
        book.clone(),
        fetch,
        keys.iter().map(|pair| pair.key.clone()).collect(),
        url.into(),
        Arc::new(move || at),
    )
}

pub async fn stored_sequence(pool: &Pool) -> Option<i64> {
    pool.read(|conn| {
        Ok(conn
            .query_row("SELECT sequence FROM capture_rules", [], |row| row.get(0))
            .ok())
    })
    .await
    .unwrap()
}

pub async fn stored_body(pool: &Pool) -> Option<Vec<u8>> {
    pool.read(|conn| {
        Ok(conn
            .query_row("SELECT body FROM capture_rules", [], |row| row.get(0))
            .ok())
    })
    .await
    .unwrap()
}

pub async fn run_sql(pool: &Pool, sql: &'static str, text: String) {
    pool.write(move |tx| {
        tx.execute(sql, [text])?;
        Ok(())
    })
    .await
    .unwrap();
}

pub async fn drop_revoked(pool: &Pool) {
    pool.write(|tx| {
        tx.execute("DROP TABLE capture_rules_revoked", [])?;
        Ok(())
    })
    .await
    .unwrap();
}

/// What the small server does with one request.
#[derive(Clone)]
pub enum Reply {
    Body(Vec<u8>),
    Status(u16),
    Redirect(String),
    /// Promises 100 bytes, sends the head and closes.
    Cut,
}

/// A small server over plain HTTP on the local network that answers from a table of paths.
pub struct Server {
    pub url: String,
    routes: Arc<Mutex<HashMap<String, Reply>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Server {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let routes: Arc<Mutex<HashMap<String, Reply>>> = Arc::default();
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let (table, log) = (routes.clone(), seen);
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(serve(stream, table.clone(), log.clone()));
            }
        });
        Self { url, routes, task }
    }

    pub fn on(&self, path: &str, reply: Reply) {
        self.routes.lock().unwrap().insert(path.into(), reply);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(
    mut stream: tokio::net::TcpStream,
    routes: Arc<Mutex<HashMap<String, Reply>>>,
    seen: Arc<Mutex<Vec<String>>>,
) {
    let mut head = Vec::new();
    let mut chunk = [0_u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => head.extend_from_slice(&chunk[..read]),
        }
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let path = text.split(' ').nth(1).unwrap_or_default().to_owned();
    seen.lock().unwrap().push(path.clone());
    let reply = routes.lock().unwrap().get(&path).cloned();
    let bytes = match reply {
        None => {
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
        }
        Some(Reply::Status(code)) => {
            format!("HTTP/1.1 {code} Status\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .into_bytes()
        }
        Some(Reply::Redirect(to)) => format!(
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes(),
        Some(Reply::Cut) => {
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec()
        }
        Some(Reply::Body(body)) => {
            let mut out = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .into_bytes();
            out.extend_from_slice(&body);
            out
        }
    };
    let _ = stream.write_all(&bytes).await;
    let _ = stream.shutdown().await;
}
