//! Post-download step runner: on `Event::Completed`, runs the enabled steps in fixed order
//! (`checksum`, `signature`, `scan`, `extract`, `run`), persists the outcome in `library_result`,
//! and emits `Event::Changed` in the same transaction.
//!
//! A step failure never moves the download out of `Completed`: `verified`, `scan`, and `failure`
//! report what was found. After a mismatch, a bad signature, or a virus, `extract` and `run` are
//! skipped and opening the file requires `accept_risk` (409 `checksum.mismatch` or
//! `scan.infected`).

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use tokio::sync::watch;
use xd_core::control::{Event, Events, Failure, Secrets, Snapshot, Stop};
use xd_core::lane::Lanes;
use xd_core::step::{Step, StepContext};
use xd_store_kit::{Pool, StoreError, StoredEvent, append};

/// Fixed execution order of post-download steps.
pub const ORDER: [&str; 5] = ["checksum", "signature", "scan", "extract", "run"];

/// Outbox cursor name used by [`Runner::listen`].
pub const LISTENER: &str = "library.after";

#[derive(Clone, Copy)]
enum Kind {
    Checksum,
    Signature,
    Scan,
    Extract,
    Run,
}

impl Kind {
    const ALL: [Self; 5] = [
        Self::Checksum,
        Self::Signature,
        Self::Scan,
        Self::Extract,
        Self::Run,
    ];

    const fn id(self) -> &'static str {
        match self {
            Self::Checksum => "checksum",
            Self::Signature => "signature",
            Self::Scan => "scan",
            Self::Extract => "extract",
            Self::Run => "run",
        }
    }
}

/// Stored outcome of post-download steps in `library_result`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepResult {
    /// Verification state: `"matched"`, `"mismatched"`, or `"unchecked"`.
    pub verified: String,
    /// Virus scan state: `"clean"`, `"infected"`, `"none"`, or `"unchecked"`.
    pub scan: String,
    /// Most dangerous failure among the steps that failed, if any.
    pub failure: Option<Failure>,
}

impl Default for StepResult {
    fn default() -> Self {
        Self {
            verified: "unchecked".to_owned(),
            scan: "unchecked".to_owned(),
            failure: None,
        }
    }
}

/// Everything the runner needs for one completed download.
pub struct Completed {
    /// Snapshot of the completed download.
    pub download: Snapshot,
    /// Paths of the finished files on disk.
    pub files: Vec<PathBuf>,
    /// Allowed lanes for any step that uses the network.
    pub lanes: Arc<dyn Lanes>,
}

/// Resolves a completed download id to its snapshot, files on disk, and allowed lanes.
#[async_trait]
pub trait CompletedLookup: Send + Sync {
    /// Returns `None` if the download was removed before the runner processed it.
    async fn lookup(&self, id: &str) -> Option<Completed>;
}

/// Checks whether opening the file is permitted, or returns the blocking failure (HTTP 409) when
/// `accept_risk` is `false`.
///
/// # Errors
/// Returns `scan.infected` when the file is infected, or `checksum.mismatch` / `signature.invalid`
/// when verification failed, unless `accept_risk` is `true`.
pub fn opening_risk(result: &StepResult, accept_risk: bool) -> Result<(), Failure> {
    if accept_risk {
        return Ok(());
    }
    if result.scan == "infected" {
        return Err(risk_failure(result, "scan.infected"));
    }
    if result.verified == "mismatched" {
        return Err(risk_failure(result, "checksum.mismatch"));
    }
    Ok(())
}

fn risk_failure(result: &StepResult, fallback: &str) -> Failure {
    match &result.failure {
        Some(failure)
            if matches!(
                failure.code.as_str(),
                "scan.infected" | "checksum.mismatch" | "signature.invalid"
            ) =>
        {
            failure.clone()
        }
        _ => Failure::new(fallback),
    }
}

/// Reads the stored step result for `download_id`, or `None` when none was recorded yet.
///
/// # Errors
/// The error of the store, or [`StoreError::Damaged`] if `failure_json` is invalid JSON.
pub async fn result_of(pool: &Pool, download_id: &str) -> Result<Option<StepResult>, StoreError> {
    let id = download_id.to_owned();
    pool.read(move |db| {
        let row: Option<(String, String, Option<String>)> = db
            .query_row(
                "SELECT verified, scan, failure_json FROM library_result WHERE download_id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        row.map(decode_row).transpose()
    })
    .await
}

fn decode_row(
    (verified, scan, failure_json): (String, String, Option<String>),
) -> Result<StepResult, StoreError> {
    let failure = failure_json
        .map(|raw| serde_json::from_str::<Failure>(&raw))
        .transpose()
        .map_err(|e| StoreError::Damaged(e.to_string()))?;
    Ok(StepResult {
        verified,
        scan,
        failure,
    })
}

/// Saves `result` in `library_result` and appends `Event::Changed` to the outbox in one
/// transaction.
///
/// # Errors
/// The error of the store.
pub async fn save_result(
    pool: &Pool,
    download_id: &str,
    revision: u64,
    result: &StepResult,
) -> Result<(), StoreError> {
    let id = download_id.to_owned();
    let verified = result.verified.clone();
    let scan = result.scan.clone();
    let failure_json = result.failure.as_ref().map(|f| json!(f).to_string());
    let event = Event::Changed {
        id: id.clone(),
        revision,
    };
    pool.write(move |tx| {
        tx.execute(
            "INSERT OR REPLACE INTO library_result(download_id, verified, scan, failure_json) \
             VALUES (?1, ?2, ?3, ?4)",
            params![id, verified, scan, failure_json],
        )?;
        append(tx, &event)?;
        Ok(())
    })
    .await
}

/// Runs enabled post-download steps in fixed order on `Event::Completed`.
pub struct Runner {
    pool: Pool,
    steps: Vec<Arc<dyn Step>>,
    secrets: Arc<dyn Secrets>,
    events: Events,
    settings: watch::Receiver<Value>,
    lookup: Arc<dyn CompletedLookup>,
}

impl Runner {
    /// Creates a runner wired to the store pool, registered steps, secrets, live events, library
    /// settings, and completed-download lookup.
    #[must_use]
    pub fn new(
        pool: Pool,
        steps: Vec<Arc<dyn Step>>,
        secrets: Arc<dyn Secrets>,
        events: Events,
        settings: watch::Receiver<Value>,
        lookup: Arc<dyn CompletedLookup>,
    ) -> Self {
        Self {
            pool,
            steps,
            secrets,
            events,
            settings,
            lookup,
        }
    }

    /// Runs all enabled post-download steps for `completed`, stores the result in `library_result`
    /// with an outbox `Event::Changed` in one transaction, and broadcasts `Event::Changed`.
    ///
    /// # Errors
    /// The error of the store when persisting the result.
    pub async fn run_download(
        &self,
        completed: &Completed,
        stop: Stop,
    ) -> Result<StepResult, StoreError> {
        let settings = self.settings.borrow().clone();
        let mut outcome = Outcome {
            result: StepResult::default(),
            files: completed.files.clone(),
            blocked: false,
            extract_failed: false,
            failure_rank: None,
        };
        for kind in Kind::ALL {
            self.run_one(kind, &settings, completed, &stop, &mut outcome)
                .await;
        }
        save_result(
            &self.pool,
            &completed.download.id,
            completed.download.revision,
            &outcome.result,
        )
        .await?;
        let _ = self.events.0.send(Event::Changed {
            id: completed.download.id.clone(),
            revision: completed.download.revision,
        });
        Ok(outcome.result)
    }

    async fn run_one(
        &self,
        kind: Kind,
        settings: &Value,
        completed: &Completed,
        stop: &Stop,
        outcome: &mut Outcome,
    ) {
        if skipped(kind, outcome) || !is_enabled(kind, settings, &completed.download) {
            return;
        }
        let Some(step) = self.steps.iter().find(|s| s.id() == kind.id()) else {
            return;
        };
        let (options, has_expected) = step_options(kind, settings, &completed.download);
        let cx = StepContext {
            download: &completed.download,
            secrets: self.secrets.as_ref(),
            lanes: completed.lanes.as_ref(),
            stop: stop.clone(),
        };
        match step.run(outcome.files.clone(), &options, cx).await {
            Ok(next_files) => {
                outcome.files = next_files;
                apply_ok(kind, has_expected, &mut outcome.result);
            }
            Err(error) => apply_err(kind, error.failure, outcome),
        }
    }

    /// Handles one stored outbox event; non-`Completed` events and removed downloads are ignored.
    ///
    /// # Errors
    /// The error of the store.
    pub async fn handle(&self, stored: &StoredEvent, stop: Stop) -> Result<(), StoreError> {
        let Event::Completed { id } = &stored.event else {
            return Ok(());
        };
        let Some(completed) = self.lookup.lookup(id).await else {
            return Ok(());
        };
        self.run_download(&completed, stop).await.map(|_| ())
    }

    /// Follows the stored event outbox until `stop`, running post-download steps for every
    /// `Event::Completed`.
    pub async fn listen(self: Arc<Self>, stop: Stop) {
        let pool = self.pool.clone();
        let step_stop = stop.clone();
        let handle = async move |stored: StoredEvent| self.handle(&stored, step_stop.clone()).await;
        xd_store_kit::listen(pool, LISTENER, handle, stop).await;
    }
}

struct Outcome {
    result: StepResult,
    files: Vec<PathBuf>,
    blocked: bool,
    extract_failed: bool,
    failure_rank: Option<u8>,
}

fn skipped(kind: Kind, outcome: &Outcome) -> bool {
    match kind {
        Kind::Extract => outcome.blocked,
        Kind::Run => outcome.blocked || outcome.extract_failed,
        Kind::Checksum | Kind::Signature | Kind::Scan => false,
    }
}

fn is_enabled(kind: Kind, settings: &Value, download: &Snapshot) -> bool {
    match kind {
        Kind::Checksum => settings
            .get("checksum")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        Kind::Signature => settings
            .get("signature")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        Kind::Scan => settings
            .get("scan")
            .and_then(Value::as_str)
            .is_some_and(|mode| mode != "off"),
        Kind::Extract => settings
            .get("extract")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        Kind::Run => run_enabled(settings, download),
    }
}

fn run_enabled(settings: &Value, download: &Snapshot) -> bool {
    match settings.get("run") {
        Some(Value::Bool(enabled)) => *enabled,
        Some(Value::Object(_)) => true,
        _ => download
            .request
            .options
            .get("run")
            .is_some_and(Value::is_object),
    }
}

fn step_options(kind: Kind, settings: &Value, download: &Snapshot) -> (Value, bool) {
    match kind {
        Kind::Checksum => checksum_options(download),
        Kind::Run => {
            let opt = download
                .request
                .options
                .get("run")
                .filter(|v| v.is_object())
                .or_else(|| settings.get("run").filter(|v| v.is_object()))
                .cloned()
                .unwrap_or_else(|| json!({}));
            (opt, false)
        }
        Kind::Signature | Kind::Scan | Kind::Extract => {
            let opt = download
                .request
                .options
                .get(kind.id())
                .cloned()
                .unwrap_or_else(|| json!({}));
            (opt, false)
        }
    }
}

fn extract_checksum(opt: Option<&Value>, key: &str) -> Option<Value> {
    let opt = opt?;
    let expected = opt.get(key)?.as_str()?.trim();
    if expected.is_empty() {
        return None;
    }
    let algorithm = opt.get("algorithm")?;
    Some(json!({ "algorithm": algorithm, "expected": expected }))
}

fn checksum_options(download: &Snapshot) -> (Value, bool) {
    let direct = extract_checksum(download.request.options.get("checksum"), "expected");
    let from_extras = extract_checksum(
        download
            .request
            .options
            .get("downloads")
            .and_then(|d| d.get("extras"))
            .and_then(|e| e.get("checksum")),
        "value",
    );
    match direct.or(from_extras) {
        Some(options) => (options, true),
        None => (json!({}), false),
    }
}

fn apply_ok(kind: Kind, has_expected: bool, result: &mut StepResult) {
    match kind {
        Kind::Checksum if has_expected => result.verified = "matched".to_owned(),
        Kind::Scan => result.scan = "clean".to_owned(),
        Kind::Checksum | Kind::Signature | Kind::Extract | Kind::Run => {}
    }
}

fn apply_err(kind: Kind, failure: Failure, outcome: &mut Outcome) {
    match (kind, failure.code.as_str()) {
        (Kind::Checksum, "checksum.mismatch") | (Kind::Signature, "signature.invalid") => {
            outcome.result.verified = "mismatched".to_owned();
            outcome.blocked = true;
        }
        (Kind::Scan, "scan.infected") => {
            outcome.result.scan = "infected".to_owned();
            outcome.blocked = true;
        }
        (Kind::Scan, "scan.no_scanner") => {
            outcome.result.scan = "none".to_owned();
        }
        (Kind::Extract, _) => {
            outcome.extract_failed = true;
        }
        _ => {}
    }
    record_failure(outcome, kind, failure);
}

fn record_failure(outcome: &mut Outcome, kind: Kind, failure: Failure) {
    let rank = severity(kind, &failure.code);
    if outcome.failure_rank.is_none_or(|current| rank > current) {
        outcome.failure_rank = Some(rank);
        outcome.result.failure = Some(failure);
    }
}

/// Priority of a step failure; larger is more dangerous (`scan` > `signature` > `checksum` > rest).
fn severity(kind: Kind, code: &str) -> u8 {
    match code {
        "scan.infected" => 6,
        "signature.invalid" => 5,
        "checksum.mismatch" => 4,
        _ => match kind {
            Kind::Scan => 3,
            Kind::Signature => 2,
            Kind::Checksum => 1,
            Kind::Extract | Kind::Run => 0,
        },
    }
}
