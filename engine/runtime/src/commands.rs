//! How everybody commands the core: the Downloads contract on the supervisor and the store.
//! A download is stored first, then handed to the supervisor, which does what the table says.
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use tokio::sync::RwLock;
use xd_core::control::{
    ControlError, Desired, Downloads, Event, Events, Failure, New, Page, Patch, Query, Snapshot,
    State, Target,
};
use xd_core::files::{Files, Removal};
use xd_core::module::Registry;
use xd_core::source::Item;
use xd_core::supervisor::{Supervisor, Work};
use xd_core::transition::Signal;
use xd_platform_files::DiskFiles;
use xd_store_kit::StoreError;

use crate::diary::Diary;
use crate::http::DEFAULT_ROOT;
use crate::recover::recover;
use crate::schedule::Scheduler;
use crate::settings::Settings;
use crate::store::SqliteDownloads;

/// The commands of the core.
pub(crate) struct Commands {
    supervisor: Arc<Supervisor>,
    store: Arc<SqliteDownloads>,
    diary: Arc<Diary>,
    events: Events,
    settings: Option<Arc<Settings>>,
    placement: Option<(Arc<RwLock<Registry>>, Arc<DiskFiles>)>,
}

impl Commands {
    pub(crate) fn new(store: Arc<SqliteDownloads>, work: Arc<dyn Work>, events: Events) -> Self {
        let diary = Arc::new(Diary::new(store.clone()));
        let supervisor = Arc::new(Supervisor::by_caller(diary.clone(), work, events.clone()));
        Self {
            supervisor,
            store,
            diary,
            events,
            settings: None,
            placement: None,
        }
    }

    /// Records a Save to folder in the library settings when a download is added.
    pub(crate) fn with_settings(mut self, settings: Arc<Settings>) -> Self {
        self.settings = Some(settings);
        self
    }

    /// Lets the placers of the modules choose the folder of a download that has none.
    /// The folder is made on the disk before the download uses it.
    pub(crate) fn with_placement(
        mut self,
        registry: Arc<RwLock<Registry>>,
        files: Arc<DiskFiles>,
    ) -> Self {
        self.placement = Some((registry, files));
        self
    }

    /// The download with the folder the placers of the modules give it, when the user chose none.
    /// The name is the one that is stored; the server is not asked yet.
    async fn placed(&self, mut snapshot: Snapshot) -> Snapshot {
        let Some((registry, files)) = &self.placement else {
            return snapshot;
        };
        let new = New {
            request: snapshot.request.clone(),
            target: snapshot.target.clone(),
            ..New::default()
        };
        let item = Item {
            name: snapshot.name.clone(),
            size: None,
            validator: None,
            modified: None,
            content_type: None,
            digests: Vec::new(),
            mirrors: Vec::new(),
        };
        let placed = registry.read().await.place(&new, &item).await;
        // A folder that cannot be made leaves the download in the default folder.
        if let Some(target) = placed
            && files.make_folder(&target.root, &target.folder).is_ok()
        {
            snapshot.target = Target {
                name: snapshot.target.name.clone(),
                ..target
            };
        }
        snapshot
    }

    /// The task that starts the queued downloads by the limits of their queues.
    pub(crate) fn scheduler(&self) -> Scheduler {
        Scheduler::new(self.store.clone(), self.supervisor.clone(), &self.events)
    }

    /// Takes every stored download under control again; those that ran start again.
    ///
    /// # Errors
    /// The error of the store.
    pub(crate) async fn adopt_stored(&self, files: &dyn Files) -> Result<(), StoreError> {
        recover(&*self.store, &self.supervisor, files)
            .await
            .map(drop)
            .map_err(inward)
    }

    /// The folder of a download that was stored. Nothing is recorded without the settings store.
    async fn remember(&self, folder: &str) {
        if let Some(settings) = &self.settings {
            settings.note_recent_folder(folder).await;
        }
    }

    /// The download, when it exists and still has the revision the caller read.
    async fn current(&self, id: &str, read: Option<u64>) -> Result<Snapshot, ControlError> {
        let now = self.get(id).await.ok_or(ControlError::NotFound)?;
        match read {
            Some(read) if read != now.revision => Err(ControlError::Conflict {
                current: now.revision,
            }),
            _ => Ok(now),
        }
    }
}

fn denied(code: &str) -> ControlError {
    ControlError::Denied { code: code.into() }
}

fn not_ready() -> ControlError {
    denied("engine.not_ready")
}

pub(crate) fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |t| i64::try_from(t.as_millis()).unwrap_or(i64::MAX))
}

/// 26 characters: the time in milliseconds, then random ones; both in the alphabet of ULID.
fn new_id() -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).expect("the system gives random bytes");
    let time = u64::try_from(now_ms()).unwrap_or_default();
    let letter = |bits: u64| char::from(ALPHABET[(bits & 31) as usize]);
    let stamp = (0..10).rev().map(|n| letter(time >> (5 * n)));
    let noise = random.iter().map(|byte| letter(u64::from(*byte)));
    format!("dl_{}", stamp.chain(noise).collect::<String>())
}

/// The name of a file without a folder, and without what a system does not allow in a name.
fn clean(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let safe: String = last
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    match safe.trim_matches([' ', '.']) {
        "" => "download".to_owned(),
        name => name.to_owned(),
    }
}

/// The download as it is stored when it is added: the name is the one the user gave, or the last
/// part of the link; the server is not asked yet.
fn made(mut new: New) -> Snapshot {
    if new.target.root.is_empty() {
        new.target.root = DEFAULT_ROOT.to_owned();
    }
    let given = new.target.name.clone();
    let name = given
        .unwrap_or_else(|| xd_source_http::file_name(&http::HeaderMap::new(), &new.request.link));
    let state = match new.desired {
        Desired::Running => State::Queued,
        Desired::Paused => State::Paused,
    };
    Snapshot {
        id: new_id(),
        name: clean(&name),
        target: new.target,
        request: new.request,
        desired: new.desired,
        state,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: new.owner,
        by: new.by,
        group: new.group,
        plan: new.plan,
        failure: None,
        added_at: now_ms(),
        revision: 1,
    }
}

/// The error of the contract as the store of the engine names it.
fn inward(error: xd_test_kit::store_suite::StoreError) -> StoreError {
    use xd_test_kit::store_suite::StoreError as Outer;
    match error {
        Outer::Full => StoreError::Full,
        Outer::Busy => StoreError::Busy,
        Outer::Damaged(text) => StoreError::Damaged(text),
        Outer::Newer { found, supported } => StoreError::Newer { found, supported },
        Outer::Sql(text) => StoreError::Sql(text),
    }
}

fn kept(error: StoreError) -> ControlError {
    denied(error.code())
}

#[async_trait]
impl Downloads for Commands {
    async fn add(&self, new: New) -> Result<String, ControlError> {
        let made = made(new);
        // Only a folder the user chose is remembered, not one a category chose.
        let chosen = made.target.folder.clone();
        let snapshot = self.placed(made).await;
        let id = snapshot.id.clone();
        let event = Event::Changed {
            id: id.clone(),
            revision: snapshot.revision,
        };
        let stored = self.diary.add(&snapshot, &event).await;
        stored.map_err(kept)?;
        self.remember(&chosen).await;
        let _ = self.events.0.send(event);
        self.supervisor.adopt(snapshot, None).await;
        Ok(id)
    }

    async fn set(
        &self,
        id: &str,
        desired: Desired,
        if_revision: Option<u64>,
    ) -> Result<(), ControlError> {
        let now = self.current(id, if_revision).await?;
        let signal = match desired {
            Desired::Running if now.state == State::Completed => {
                return Err(denied("download.completed"));
            }
            Desired::Running => Signal::Start,
            Desired::Paused => Signal::Stop,
        };
        self.supervisor.signal(id, 0, signal).await;
        Ok(())
    }

    async fn hold(&self, id: &str, reason: Failure) -> Result<(), ControlError> {
        self.current(id, None).await?;
        self.supervisor.signal(id, 0, Signal::Hold(reason)).await;
        Ok(())
    }

    async fn clear(&self, id: &str, code: &str) -> Result<(), ControlError> {
        let now = self.current(id, None).await?;
        if now.hold.is_some_and(|hold| hold.code == code) {
            self.supervisor.signal(id, 0, Signal::Clear).await;
        }
        Ok(())
    }

    /// Only `urgent` is wired: `true` makes the download urgent, `false` and nothing change
    /// nothing. The other choices cannot be changed while the supervisor holds the download, so
    /// a change of them is refused with `engine.not_ready` and nothing is done.
    async fn patch(
        &self,
        id: &str,
        patch: Patch,
        if_revision: Option<u64>,
    ) -> Result<(), ControlError> {
        self.current(id, if_revision).await?;
        let others = patch.request.is_some()
            || patch.plan.is_some()
            || patch.group.is_some()
            || patch.target.is_some();
        if others {
            return Err(not_ready());
        }
        match patch.urgent {
            Some(true) => self.supervisor.urgent(id).await,
            _ => Ok(()),
        }
    }

    /// Takes the download out of the supervisor and the store; the downloads that it paused as an
    /// urgent one start again. Only `files: None` is wired: the files stay on the disk, and a
    /// removal that asks for more is refused with `engine.not_ready` before anything is done.
    async fn remove(
        &self,
        id: &str,
        files: Option<Removal>,
        if_revision: Option<u64>,
    ) -> Result<(), ControlError> {
        self.current(id, if_revision).await?;
        if files.is_some() {
            return Err(not_ready());
        }
        let (snapshot, mark) = self
            .supervisor
            .forget(id)
            .await
            .ok_or(ControlError::NotFound)?;
        let event = Event::Removed { id: id.to_owned() };
        if let Err(error) = self.store.delete(id, &event).await {
            // Still stored, so it stays under control.
            self.supervisor.adopt(snapshot, mark).await;
            return Err(kept(error));
        }
        let _ = self.events.0.send(event);
        self.supervisor.release(id).await;
        Ok(())
    }

    async fn get(&self, id: &str) -> Option<Snapshot> {
        self.store.one(id).await.ok().flatten()
    }

    async fn list(&self, query: Query) -> Page {
        self.store.page(&query).await.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tokio::sync::{RwLock, broadcast};
    use xd_core::control::{Plan, Target};
    use xd_core::module::Registry;
    use xd_core::source::Request;
    use xd_platform_files::DiskFiles;

    /// Commands over a store in a temporary folder, with no module: nothing can be loaded.
    async fn commands(dir: &std::path::Path) -> (Commands, Arc<SqliteDownloads>) {
        let pool = xd_store_kit::open(&dir.join("engine.db")).await.unwrap();
        let store = Arc::new(SqliteDownloads::open(pool.clone()).await.unwrap());
        xd_insight::prepare(&pool).await.unwrap();
        let files = Arc::new(DiskFiles::new(BTreeMap::new()));
        let registry = Arc::new(RwLock::new(Registry::default()));
        let work = Arc::new(crate::transfer::Transfer::new(
            registry,
            files,
            Arc::new(xd_api_kit::ProgressHub::new()),
        ));
        let events = Events(broadcast::channel(16).0);
        (Commands::new(store.clone(), work, events), store)
    }

    fn new(link: &str, desired: Desired) -> New {
        New {
            request: Request {
                link: link.into(),
                ..Request::default()
            },
            desired,
            owner: "local".into(),
            by: "user".into(),
            ..New::default()
        }
    }

    #[test]
    fn an_id_has_26_characters_after_dl_and_is_new_every_time() {
        let (a, b) = (new_id(), new_id());
        assert!(a.starts_with("dl_"), "{a}");
        assert_eq!(a.len(), 29, "{a}");
        assert!(a[3..].bytes().all(|c| c.is_ascii_alphanumeric()));
        assert_ne!(a, b);
    }

    #[test]
    fn a_name_is_one_part_that_every_system_accepts() {
        let names = [
            ("a/b\\c.txt", "c.txt"),
            ("a<b>:c\"d|e?f*.bin", "a_b__c_d_e_f_.bin"),
            ("line\nbreak", "line_break"),
            ("  ..  ", "download"),
            ("", "download"),
        ];
        for (name, clean_name) in names {
            assert_eq!(clean(name), clean_name, "{name:?}");
        }
    }

    #[test]
    fn a_new_download_is_named_by_the_user_or_by_its_link() {
        let by_link = made(new("https://h/dir/file%20one.zip?x=1", Desired::Running));
        assert_eq!(by_link.name, "file one.zip");
        assert_eq!((by_link.state, by_link.revision), (State::Queued, 1));
        assert_eq!(by_link.target.root, DEFAULT_ROOT);
        let mut own = new("https://h/x", Desired::Paused);
        own.target = Target {
            root: "other".into(),
            folder: "f".into(),
            name: Some("mine.bin".into()),
        };
        own.plan = Plan::default();
        let made = made(own);
        assert_eq!(
            (made.name.as_str(), made.state),
            ("mine.bin", State::Paused)
        );
        assert_eq!(made.target.root, "other");
    }

    #[test]
    fn the_error_of_the_contract_is_the_error_of_the_store() {
        use xd_test_kit::store_suite::StoreError as Outer;
        let pairs = [
            (Outer::Full, StoreError::Full),
            (Outer::Busy, StoreError::Busy),
            (Outer::Damaged("a".into()), StoreError::Damaged("a".into())),
            (
                Outer::Newer {
                    found: 3,
                    supported: 2,
                },
                StoreError::Newer {
                    found: 3,
                    supported: 2,
                },
            ),
            (Outer::Sql("b".into()), StoreError::Sql("b".into())),
        ];
        for (outer, inner) in pairs {
            assert_eq!(inward(outer), inner);
        }
    }

    #[test]
    fn a_store_error_is_denied_with_its_code() {
        assert_eq!(kept(StoreError::Busy), denied("store.busy"));
        assert_eq!(kept(StoreError::Full), denied("disk.full"));
    }

    #[tokio::test]
    async fn commands_for_an_unknown_download_find_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _) = commands(dir.path()).await;
        let set = commands.set("dl_x", Desired::Running, None).await;
        assert_eq!(set, Err(ControlError::NotFound));
        let hold = commands.hold("dl_x", Failure::new("a")).await;
        assert_eq!(hold, Err(ControlError::NotFound));
        assert_eq!(
            commands.clear("dl_x", "a").await,
            Err(ControlError::NotFound)
        );
        assert!(commands.get("dl_x").await.is_none());
        assert!(commands.list(Query::default()).await.items.is_empty());
    }

    #[tokio::test]
    async fn a_command_with_an_old_revision_is_a_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _) = commands(dir.path()).await;
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        let old = commands.set(&id, Desired::Running, Some(7)).await;
        assert_eq!(old, Err(ControlError::Conflict { current: 1 }));
        let now = commands.set(&id, Desired::Running, Some(1)).await;
        assert_eq!(now, Ok(()));
    }

    #[tokio::test]
    async fn the_other_choices_of_a_download_are_not_ready_and_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _) = commands(dir.path()).await;
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        let patches = [
            Patch {
                request: Some(Request::default()),
                ..Patch::default()
            },
            Patch {
                plan: Some(Plan::default()),
                ..Patch::default()
            },
            Patch {
                group: Some(None),
                ..Patch::default()
            },
            Patch {
                target: Some(Target::default()),
                urgent: Some(true),
                ..Patch::default()
            },
        ];
        for patch in patches {
            assert_eq!(commands.patch(&id, patch, None).await, Err(not_ready()));
        }
        assert_eq!(commands.get(&id).await.unwrap().state, State::Paused);
    }

    #[tokio::test]
    async fn a_change_of_an_unknown_download_or_with_an_old_revision_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _) = commands(dir.path()).await;
        let urgent = Patch {
            urgent: Some(true),
            ..Patch::default()
        };
        let none = commands.patch("dl_x", urgent.clone(), None).await;
        assert_eq!(none, Err(ControlError::NotFound));
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        let old = commands.patch(&id, urgent, Some(7)).await;
        assert_eq!(old, Err(ControlError::Conflict { current: 1 }));
        assert_eq!(commands.get(&id).await.unwrap().state, State::Paused);
    }

    #[tokio::test]
    async fn urgent_false_and_no_urgent_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _) = commands(dir.path()).await;
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        for urgent in [Some(false), None] {
            let patch = Patch {
                urgent,
                ..Patch::default()
            };
            assert_eq!(commands.patch(&id, patch, Some(1)).await, Ok(()));
        }
        let now = commands.get(&id).await.unwrap();
        assert_eq!((now.state, now.revision), (State::Paused, 1));
    }

    #[tokio::test]
    async fn urgent_true_goes_to_the_supervisor_which_refuses_a_completed_download() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store) = commands(dir.path()).await;
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        let mut done = store.one(&id).await.unwrap().unwrap();
        done.state = State::Completed;
        store.put(&done, None, None).await.unwrap();
        commands
            .adopt_stored(&DiskFiles::new(BTreeMap::new()))
            .await
            .unwrap();
        let urgent = Patch {
            urgent: Some(true),
            ..Patch::default()
        };
        let refused = commands.patch(&id, urgent, None).await;
        assert_eq!(refused, Err(denied("download.completed")));
    }

    #[tokio::test]
    async fn a_removal_of_an_unknown_download_or_with_an_old_revision_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _) = commands(dir.path()).await;
        let none = commands.remove("dl_x", None, None).await;
        assert_eq!(none, Err(ControlError::NotFound));
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        let old = commands.remove(&id, None, Some(7)).await;
        assert_eq!(old, Err(ControlError::Conflict { current: 1 }));
        assert!(commands.get(&id).await.is_some());
    }

    #[tokio::test]
    async fn a_removal_that_asks_for_the_files_is_not_ready_and_removes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _) = commands(dir.path()).await;
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        for how in [Removal::Trash, Removal::Delete] {
            let refused = commands.remove(&id, Some(how), None).await;
            assert_eq!(refused, Err(not_ready()));
        }
        assert!(commands.get(&id).await.is_some());
        assert_eq!(commands.supervisor.state(&id).await, Some(State::Paused));
    }

    #[tokio::test]
    async fn a_removal_takes_the_download_out_of_the_store_and_the_supervisor_and_tells_it() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store) = commands(dir.path()).await;
        let mut heard = commands.events.0.subscribe();
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        assert_eq!(commands.remove(&id, None, Some(1)).await, Ok(()));
        assert!(commands.get(&id).await.is_none());
        assert_eq!(commands.supervisor.state(&id).await, None);
        let added = Event::Changed {
            id: id.clone(),
            revision: 1,
        };
        assert_eq!(heard.recv().await.unwrap(), added);
        let removed = Event::Removed { id };
        assert_eq!(heard.recv().await.unwrap(), removed);
        assert_eq!(store.events().await.unwrap(), [added, removed]);
    }

    #[tokio::test]
    async fn a_download_that_is_in_the_store_only_cannot_be_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store) = commands(dir.path()).await;
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        let other = made(new("https://h/b", Desired::Paused));
        store.put(&other, None, None).await.unwrap();
        let gone = commands.remove(&other.id, None, None).await;
        assert_eq!(gone, Err(ControlError::NotFound));
        assert!(commands.get(&other.id).await.is_some());
        assert!(commands.get(&id).await.is_some());
    }

    #[tokio::test]
    async fn a_removal_the_store_refuses_leaves_the_download_under_control() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store) = commands(dir.path()).await;
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        // Another connection takes the table away, so the delete cannot work.
        let pool = xd_store_kit::open(&dir.path().join("engine.db"))
            .await
            .unwrap();
        let rename = |tx: &xd_store_kit::Tx<'_>| {
            tx.execute("ALTER TABLE library_search RENAME TO away", [])?;
            Ok(())
        };
        pool.write(rename).await.unwrap();
        let refused = commands.remove(&id, None, None).await;
        assert_eq!(refused, Err(denied("store.failed")));
        assert_eq!(commands.supervisor.state(&id).await, Some(State::Paused));
        assert!(store.one(&id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn only_the_reason_that_is_named_is_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store) = commands(dir.path()).await;
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        let mut held = store.one(&id).await.unwrap().unwrap();
        held.state = State::Held;
        held.desired = Desired::Running;
        held.hold = Some(Failure::new("vpn.down"));
        store.put(&held, None, None).await.unwrap();
        let files = DiskFiles::new(BTreeMap::new());
        commands.adopt_stored(&files).await.unwrap();
        commands.clear(&id, "other").await.unwrap();
        assert_eq!(commands.get(&id).await.unwrap().state, State::Held);
        commands.clear(&id, "vpn.down").await.unwrap();
        commands.scheduler().fill().await;
        // Nothing can load the link, so the download that goes on fails at once.
        let failed = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                let now = commands.get(&id).await.unwrap();
                if now.state == State::Failed {
                    return now;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let code = failed.failure.map(|failure| failure.code);
        assert_eq!(code.as_deref(), Some("source.unsupported"));
        commands.hold(&id, Failure::new("vpn.down")).await.unwrap();
    }
}
