//! What a download is, how it is commanded, and what the core tells others.
use crate::{files::Removal, source::Request};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tokio::sync::{broadcast, watch};

/// Bytes a transfer may use now. Every source asks, so one limit holds for all of them.
#[async_trait]
pub trait Budget: Send + Sync {
    /// Waits until some bytes are allowed and returns how many, at most `want`.
    async fn take(&self, want: u32) -> u32;
}
/// Tells a running task to end. Data that is already written stays.
#[derive(Clone)]
pub struct Stop(pub watch::Receiver<bool>);
impl Stop {
    /// Returns when the task has to end, also when the sender is gone.
    pub async fn wait(&mut self) {
        let _ = self.0.wait_for(|s| *s).await;
    }
}
/// What the user wants. The engine reports what really happens in [`State`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Desired {
    /// Download as soon as it is allowed.
    #[default]
    Running,
    /// Keep everything and use no network.
    Paused,
}
/// What really happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Something forbids it for now; `Snapshot::hold` says what.
    Held,
    /// Waits for its turn.
    Queued,
    /// Asks the server or loads data.
    Running,
    /// The user or another download stopped it.
    Paused,
    /// The file is complete, checked and at its final place.
    Completed,
    /// Ended with `Snapshot::failure`.
    Failed,
}
/// Why a command was not done.
#[derive(Debug, PartialEq, Eq)]
pub enum ControlError {
    /// No download has this id.
    NotFound,
    /// The server cannot continue, so starting again would lose data; the caller has to say so explicitly.
    NotResumable,
    /// The caller read an older revision; `current` is the one that exists.
    Conflict {
        /// The revision that exists now.
        current: u64,
    },
    /// A gate said no.
    Denied {
        /// Stable code for the client.
        code: String,
    },
}
impl ControlError {
    /// The stable code of the error, listed in `api/errors.toml`. A denial has the code of its gate.
    pub fn code(&self) -> &str {
        match self {
            Self::NotFound => "download.missing",
            Self::NotResumable => "download.not_resumable",
            Self::Conflict { .. } => "revision.old",
            Self::Denied { code } => code,
        }
    }
}
/// Where the finished file goes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    /// Id of an allowed folder; empty: the default folder.
    pub root: String,
    /// Folder below it, `/` between the parts; empty: chosen by the category rules.
    pub folder: String,
    /// `None`: the name the server gives.
    pub name: Option<String>,
}
/// One download as others see it.
#[derive(Clone, Debug)]
pub struct Snapshot {
    /// Stable id, `dl_` and 26 characters.
    pub id: String,
    /// File name shown to the user.
    pub name: String,
    /// Where it goes.
    pub target: Target,
    /// What to load.
    pub request: Request,
    /// What the user wants.
    pub desired: Desired,
    /// What really happens.
    pub state: State,
    /// Code of what forbids it while `state` is `Held`.
    pub hold: Option<Failure>,
    /// Id of the urgent download that paused this one. `None` when the user paused it.
    pub paused_by: Option<String>,
    /// Bytes that are safe on the disk. Not part of the revision.
    pub done: u64,
    /// `None` while the size is unknown.
    pub size: Option<u64>,
    /// User it belongs to; `local` without user accounts.
    pub owner: String,
    /// Who added it: `user`, `extension`, `cli`, `api:<key>`, `schedule`, `job:<id>`, `subscription:<id>`, `assist`, `mcp:<client>`, `plugin:<id>`.
    pub by: String,
    /// Bundle it is in.
    pub group: Option<String>,
    /// Choices of the user for this download.
    pub plan: Plan,
    /// Why it failed.
    pub failure: Option<Failure>,
    /// Unix time in milliseconds.
    pub added_at: i64,
    /// Grows with every change except `done`; the API sends it as the ETag.
    pub revision: u64,
}
/// What the user may change while it runs. `None` keeps the automatic or unlimited default; a client sends `null`, never 0.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// `None`: the engine finds the best number.
    pub connections: Option<u16>,
    /// `None`: no limit.
    pub bytes_per_sec: Option<u64>,
    /// `None`: the main queue.
    pub queue: Option<String>,
    /// 1 high, 0 normal, -1 low.
    pub priority: i8,
}
/// A change; fields that are `None` stay as they are.
#[derive(Clone, Debug, Default)]
pub struct Patch {
    /// New link and what belongs to it.
    pub request: Option<Request>,
    /// New choices.
    pub plan: Option<Plan>,
    /// `Some(None)` takes it out of its bundle.
    pub group: Option<Option<String>>,
    /// New place or name; the unfinished file moves along.
    pub target: Option<Target>,
    /// `Some(true)` makes it urgent: the others of its queue wait until it ends. `Some(false)`
    /// and `None` change nothing.
    pub urgent: Option<bool>,
}
/// A code and its values, never a sentence: each client words it in its own language.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    /// Stable code such as `disk.full`, listed in `api/errors.toml`.
    pub code: String,
    /// Numbers and names for the sentence. Never a secret, a full link or a path outside the download folder.
    pub values: BTreeMap<String, String>,
}
impl Failure {
    /// A failure without values.
    pub fn new(code: &str) -> Self {
        Self {
            code: code.into(),
            values: BTreeMap::new(),
        }
    }
    /// Adds one value.
    pub fn with(mut self, key: &str, value: impl ToString) -> Self {
        self.values.insert(key.into(), value.to_string());
        self
    }
}
/// A download to be added.
#[derive(Clone, Debug, Default)]
pub struct New {
    /// What to load.
    pub request: Request,
    /// Where it goes.
    pub target: Target,
    /// Start now or only store it.
    pub desired: Desired,
    /// User it belongs to.
    pub owner: String,
    /// Who adds it, see [`Snapshot::by`].
    pub by: String,
    /// Bundle.
    pub group: Option<String>,
    /// Choices.
    pub plan: Plan,
}
/// What part of the list is wanted. `Default` is the first 100 of everybody, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// Only this user. An API route of a normal user always sets it.
    pub owner: Option<String>,
    /// Only these states; empty: all.
    pub states: Vec<State>,
    /// Only this queue.
    pub queue: Option<String>,
    /// Only this bundle.
    pub group: Option<String>,
    /// Part of the name or the site, upper and lower case are equal.
    pub search: Option<String>,
    /// Filters of modules, for example `("tag", "Linux")`. The store returns nothing for a name it does not know; the API refuses it before.
    pub filter: Vec<(String, String)>,
    /// Order; the default is the newest first.
    pub sort: Sort,
    /// Entries to leave out before the first one, for a jump in the list. Not together with `after`.
    pub skip: u32,
    /// `next` of the page before; only valid with the same filter and order.
    pub after: Option<String>,
    /// 1 to 500; 0 means 100.
    pub limit: u16,
}
/// Order of the list. Equal values are ordered by id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    /// Field.
    pub by: SortBy,
    /// Largest or newest first.
    pub down: bool,
}
impl Default for Sort {
    fn default() -> Self {
        Self {
            by: SortBy::Added,
            down: true,
        }
    }
}
/// Field the list is ordered by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    /// Time it was added.
    Added,
    /// Name.
    Name,
    /// Size; unknown sizes come last.
    Size,
    /// State, in the order of [`State`].
    State,
    /// Order in the queue; only with `Query::queue`.
    Place,
}
/// One page of the list.
#[derive(Clone, Debug, Default)]
pub struct Page {
    /// Downloads in order.
    pub items: Vec<Snapshot>,
    /// `None` on the last page.
    pub next: Option<String>,
}
/// Answer of a gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No objection.
    Allow,
    /// Store it but do not start it, with the reason.
    Hold(Failure),
    /// Do not store it.
    Deny {
        /// Stable code.
        code: String,
    },
}
/// Asked before any download starts, whoever added it. It sees who asks, so a rule for an AI does not hit the user.
#[async_trait]
pub trait Gate: Send + Sync {
    /// Decides about one download; all gates must allow it.
    async fn check(&self, new: &New) -> Verdict;
}
/// How everybody commands the core: an API route, the schedule, a job, an AI.
///
/// `if_revision`: `Some` refuses the command with `Conflict` when the download changed since; `None` applies it to the newest state.
#[async_trait]
pub trait Downloads: Send + Sync {
    /// Asks the gates, stores the download and returns its id.
    async fn add(&self, new: New) -> Result<String, ControlError>;
    /// Start or pause. Repeating the same wish changes nothing, with one exception: `Running` on a failed download tries it again.
    async fn set(
        &self,
        id: &str,
        desired: Desired,
        if_revision: Option<u64>,
    ) -> Result<(), ControlError>;
    /// Forbids it for now, also while it runs. A module calls this when its rule changes (battery, metered network, quota, schedule).
    async fn hold(&self, id: &str, reason: Failure) -> Result<(), ControlError>;
    /// Holds a download that has failed. A failed download ignores `hold`, so the plain way is a
    /// start and a hold after it; the download may fail again between the two. An implementation
    /// that can do both in one step should, and should leave a download that has not failed as it
    /// is. The default does the plain way.
    async fn hold_failed(&self, id: &str, reason: Failure) -> Result<(), ControlError> {
        self.set(id, Desired::Running, None).await?;
        self.hold(id, reason).await
    }
    /// Takes the reason away when it is still held with this code; then it goes on by the wish of the user.
    async fn clear(&self, id: &str, code: &str) -> Result<(), ControlError>;
    /// Change the link, the choices, the bundle or the place.
    async fn patch(
        &self,
        id: &str,
        patch: Patch,
        if_revision: Option<u64>,
    ) -> Result<(), ControlError>;
    /// Take it out of the list. `files`: `None` leaves the files on the disk.
    async fn remove(
        &self,
        id: &str,
        files: Option<Removal>,
        if_revision: Option<u64>,
    ) -> Result<(), ControlError>;
    /// One download.
    async fn get(&self, id: &str) -> Option<Snapshot>;
    /// One page of the list. The store reads only this page.
    async fn list(&self, query: Query) -> Page;
}
/// A fact that happened. Stored in the same transaction as the change. Progress is not an event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// The file is complete and at its place.
    Completed {
        /// Download.
        id: String,
    },
    /// It ended with a failure.
    Failed {
        /// Download.
        id: String,
        /// Why.
        failure: Failure,
    },
    /// Added, or a field other than `done` changed.
    Changed {
        /// Download.
        id: String,
        /// The new revision.
        revision: u64,
    },
    /// Taken out of the list.
    Removed {
        /// Download.
        id: String,
    },
    /// A fact of a module.
    Module {
        /// Name with the module first, for example `schedule.started`.
        name: String,
        /// Grows when the meaning of `data` changes.
        version: u16,
        /// Id of the object it is about.
        subject: String,
        /// Fields of this kind.
        data: serde_json::Value,
    },
}
/// Where modules listen while the engine runs. A listener that must not miss anything reads the stored events.
#[derive(Clone)]
pub struct Events(pub broadcast::Sender<Event>);
/// Which lanes a download may use. Asked before every new connection and again when a lane or a rule changes; connections over a lane that is no longer allowed are closed.
#[async_trait]
pub trait LanePolicy: Send + Sync {
    /// `None`: no opinion. An empty list: none may be used, so the download waits instead of leaking elsewhere.
    async fn allowed(&self, download: &Snapshot) -> Option<Vec<String>>;
}
/// Why a secret cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretError {
    /// The store of the system is locked: `secrets.locked`.
    Locked,
    /// No such reference: `secrets.missing`.
    Missing,
    /// The system refused: `secrets.denied`.
    Denied,
}
/// Passwords and keys. The value never enters a snapshot, an event, the database or a log.
#[async_trait]
pub trait Secrets: Send + Sync {
    /// Opens the reference a request carries.
    async fn open(&self, reference: &str) -> Result<Secret, SecretError>;
    /// Stores a value under a name such as `site/lms.hust.edu.vn` and returns that name as the reference.
    async fn put(&self, name: &str, secret: Secret) -> Result<String, SecretError>;
    /// Forgets it.
    async fn remove(&self, reference: &str) -> Result<(), SecretError>;
}
/// A value that is never printed.
#[derive(Clone)]
pub struct Secret(pub String);
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}
