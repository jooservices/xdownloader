//! The signed site rules in use, and the daily check that brings a newer file.
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use hyper::header::LOCATION;
use hyper::{Request, Uri};
use tokio::sync::Mutex as Turn;
use tokio::time::{Instant, timeout_at};
use url::Url;
use xd_core::control::{Failure, Stop};
use xd_core::lane::Lane;
use xd_core::source::Purpose;
use xd_net_kit::{Client, next_hop};
use xd_store_kit::{Pool, StoreError};

use crate::app::policy::current as current_policy;
use crate::app::resolve::read_limited;
use crate::domain::policy::CaptureRule;
use crate::domain::rules::{Checked, MAX_BYTES, check, newly_revoked, trusted, verify};
use crate::http::captures::Clock;
use crate::store;

/// The rule file of the latest release of the project; its signature lies at this address plus `.minisig`.
pub const RULES_URL: &str =
    "https://github.com/jooservices/xdownloader/releases/latest/download/rules.json";
/// The time to the next check after a file was current or was loaded.
pub const EVERY: Duration = Duration::from_secs(24 * 3600);
/// The time to the next check after a refusal or an unavailable file.
pub const RETRY: Duration = Duration::from_secs(3600);
/// The most redirects that are followed for one file.
const MAX_HOPS: u8 = 5;
/// The longest time for one download.
const LIMIT: Duration = Duration::from_secs(30);

/// The verified rules of the last good file. A new file replaces them in one step.
pub struct RuleBook {
    rules: Mutex<Arc<Vec<CaptureRule>>>,
}

impl RuleBook {
    /// A book without rules.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            rules: Mutex::new(Arc::new(Vec::new())),
        }
    }

    /// The rules in use now: a cheap snapshot that no writer waits for.
    #[must_use]
    pub fn rules(&self) -> Arc<Vec<CaptureRule>> {
        Arc::clone(&self.rules.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(crate) fn replace(&self, rules: Vec<CaptureRule>) {
        *self.rules.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(rules);
    }

    /// Loads the stored file and verifies it again with the keys of this moment: the signature and the
    /// revoked set, not the expiry and not the sequence. A file that no longer verifies gives no rules.
    ///
    /// # Errors
    /// The error of the store.
    pub async fn load(pool: &Pool, keys: &[String]) -> Result<Self, StoreError> {
        let row = store::load_rules(pool).await?;
        let book = Self::empty();
        if row.stored.sequence.is_some() {
            let keys = trusted(keys);
            if let Ok((file, _)) =
                verify(&row.stored.body, &row.signature, &keys, &row.stored.revoked)
            {
                book.replace(file.rules);
            }
        }
        Ok(book)
    }
}

/// Gets a file from the address that the product chose.
#[async_trait]
pub trait Fetch: Send + Sync {
    /// The body of `url`.
    ///
    /// # Errors
    /// `rules.unavailable` for anything but a whole answer 200 of at most 1 000 000 bytes.
    async fn get(&self, url: &str) -> Result<Bytes, Failure>;
}

fn unavailable(why: &str) -> Failure {
    Failure::new("rules.unavailable").with("why", why)
}

/// Gets the files over a lane with net-kit: the engine opens no socket of its own.
pub struct NetFetch {
    client: Client,
    lane: Arc<dyn Lane>,
}

impl NetFetch {
    /// A fetch that asks with `client` over `lane`.
    #[must_use]
    pub fn new(client: Client, lane: Arc<dyn Lane>) -> Self {
        Self { client, lane }
    }

    async fn hop(&self, url: &Url) -> Result<hyper::Response<hyper::body::Incoming>, Failure> {
        let uri = url
            .as_str()
            .parse::<Uri>()
            .map_err(|_| unavailable("address"))?;
        let mut request = Request::new(Bytes::new());
        *request.uri_mut() = uri;
        request.extensions_mut().insert(Purpose::User);
        self.client
            .send(self.lane.as_ref(), request)
            .await
            .map_err(|_| unavailable("connection"))
    }

    async fn answer(&self, start: &str) -> Result<hyper::Response<hyper::body::Incoming>, Failure> {
        let mut url = Url::parse(start).map_err(|_| unavailable("address"))?;
        for hop in 0..=MAX_HOPS {
            let response = self.hop(&url).await?;
            if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                return Ok(response);
            }
            let location = response
                .headers()
                .get(LOCATION)
                .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
                .ok_or_else(|| unavailable("redirect"))?;
            if hop == MAX_HOPS {
                break;
            }
            (url, _) = next_hop(&url, &location, &[], hop).map_err(|_| unavailable("redirect"))?;
        }
        Err(unavailable("redirects"))
    }

    async fn fetch(&self, url: &str, deadline: Instant) -> Result<Bytes, Failure> {
        let response = self.answer(url).await?;
        if response.status().as_u16() != 200 {
            return Err(unavailable("status"));
        }
        let body = read_limited(response.into_body(), MAX_BYTES + 1, deadline)
            .await
            .map_err(|_| unavailable("body"))?;
        if body.len() > MAX_BYTES {
            return Err(unavailable("size"));
        }
        Ok(Bytes::from(body))
    }
}

#[async_trait]
impl Fetch for NetFetch {
    async fn get(&self, url: &str) -> Result<Bytes, Failure> {
        let deadline = Instant::now() + LIMIT;
        timeout_at(deadline, self.fetch(url, deadline))
            .await
            .unwrap_or_else(|_| Err(unavailable("time")))
    }
}

/// The result of one round of the updater.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// No request was made: no trusted key, or `update_rules` is off.
    Idle,
    /// The file is the one in use.
    Current,
    /// A new file is in use now.
    Loaded {
        /// Its sequence.
        sequence: u64,
    },
    /// The file or the store was refused; the rules in use did not change.
    Refused {
        /// The code of the failure, `rules.*` for a file.
        code: String,
    },
}

impl Outcome {
    /// The wait before the next round.
    #[must_use]
    pub const fn next(&self) -> Duration {
        match self {
            Self::Current | Self::Loaded { .. } => EVERY,
            Self::Idle | Self::Refused { .. } => RETRY,
        }
    }
}

/// Checks the release for a newer file and brings a good one into the [`RuleBook`].
pub struct Updater {
    pool: Pool,
    book: Arc<RuleBook>,
    fetch: Arc<dyn Fetch>,
    keys: Vec<String>,
    url: String,
    clock: Clock,
    turn: Turn<()>,
}

fn of_store(error: &StoreError) -> Failure {
    Failure::new(error.code())
}

impl Updater {
    /// An updater that asks `url` with `fetch`, trusts `keys` and the built-in key, and reads `clock` for the end date.
    #[must_use]
    pub fn new(
        pool: Pool,
        book: Arc<RuleBook>,
        fetch: Arc<dyn Fetch>,
        keys: Vec<String>,
        url: String,
        clock: Clock,
    ) -> Self {
        Self {
            pool,
            book,
            fetch,
            keys,
            url,
            clock,
            turn: Turn::new(()),
        }
    }

    /// One round: it never panics, and a refused or failed file changes nothing. One round runs at a time.
    pub async fn once(&self) -> Outcome {
        let _turn = self.turn.lock().await;
        match self.round().await {
            Ok(outcome) => outcome,
            Err(failure) => Outcome::Refused { code: failure.code },
        }
    }

    async fn round(&self) -> Result<Outcome, Failure> {
        let policy = current_policy(&self.pool).await.map_err(|e| of_store(&e))?;
        let keys = trusted(&self.keys);
        if !policy.update_rules || keys.is_empty() {
            return Ok(Outcome::Idle);
        }
        let row = store::load_rules(&self.pool)
            .await
            .map_err(|e| of_store(&e))?;
        let body = self.fetch.get(&self.url).await?;
        let signature = self.fetch.get(&format!("{}.minisig", self.url)).await?;
        let signature =
            String::from_utf8(signature.to_vec()).map_err(|_| Failure::new("rules.signature"))?;
        let now = (self.clock)();
        match check(&body, &signature, &keys, &row.stored, now)? {
            Checked::Current => Ok(Outcome::Current),
            Checked::New { file, .. } => {
                let revoked = newly_revoked(&file, &row.stored);
                let sequence = file.sequence;
                store::save_rules(&self.pool, sequence, body.to_vec(), signature, revoked)
                    .await
                    .map_err(|e| of_store(&e))?;
                self.book.replace(file.rules);
                Ok(Outcome::Loaded { sequence })
            }
        }
    }

    /// Checks at start, then after [`EVERY`] when the file was current or loaded, and after [`RETRY`] after
    /// anything else. Ends at once on `stop`, also in the middle of a download, and then saves nothing.
    pub async fn run(self, mut stop: Stop, report: impl Fn(&Outcome) + Send + Sync) {
        loop {
            let outcome = tokio::select! {
                () = stop.wait() => return,
                outcome = self.once() => outcome,
            };
            report(&outcome);
            tokio::select! {
                () = stop.wait() => return,
                () = tokio::time::sleep(outcome.next()) => {}
            }
        }
    }
}
