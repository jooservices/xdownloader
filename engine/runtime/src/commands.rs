//! How everybody commands the core: the Downloads contract on the supervisor and the store.
//! A download is stored first, then handed to the supervisor, which does what the table says.
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use tokio::sync::RwLock;
use xd_core::control::{
    ControlError, Desired, Downloads, Event, Events, Failure, New, Page, Patch, Plan, Query,
    Snapshot, State, Target,
};
use xd_core::files::{Files, OnExisting, Removal};
use xd_core::module::Registry;
use xd_core::source::Item;
use xd_core::supervisor::{Supervisor, Work, on_existing_of};
use xd_core::transition::Signal;
use xd_platform_files::DiskFiles;
use xd_store_kit::StoreError;

use crate::diary::Diary;
use crate::http::{DEFAULT_ROOT, RequestPatch, request_patch};
use crate::placed;
use crate::recover::recover;
use crate::schedule::Scheduler;
use crate::settings::Settings;
use crate::store::SqliteDownloads;

/// The commands of the core.
pub(crate) struct Commands {
    supervisor: Arc<Supervisor>,
    store: Arc<SqliteDownloads>,
    events: Events,
    settings: Option<Arc<Settings>>,
    placement: Option<(Arc<RwLock<Registry>>, Arc<DiskFiles>)>,
}

impl Commands {
    #[cfg(test)]
    pub(crate) fn new(store: Arc<SqliteDownloads>, work: Arc<dyn Work>, events: Events) -> Self {
        Self::with_clock(store, work, events, Arc::new(now_ms))
    }

    pub(crate) fn with_clock(
        store: Arc<SqliteDownloads>,
        work: Arc<dyn Work>,
        events: Events,
        clock: crate::Clock,
    ) -> Self {
        let diary = Arc::new(Diary::with_clock(store.clone(), clock));
        let supervisor = Arc::new(Supervisor::by_caller(diary, work, events.clone()));
        Self {
            supervisor,
            store,
            events,
            settings: None,
            placement: None,
        }
    }

    /// The supervisor under these commands, for read-only lookups such as duplicate detection.
    pub(crate) fn supervisor(&self) -> Arc<Supervisor> {
        self.supervisor.clone()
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
    async fn placed(&self, mut new: New) -> New {
        let Some((registry, files)) = &self.placement else {
            return new;
        };
        let raw_name = new.target.name.clone().unwrap_or_else(|| {
            xd_source_http::file_name(&http::HeaderMap::new(), &new.request.link)
        });
        let item = Item {
            name: xd_core::names::legal(&raw_name, xd_core::names::System::Windows),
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
            new.target = Target {
                name: new.target.name.clone(),
                ..target
            };
        }
        new
    }

    /// Downloads a completed download again, refusing any download that is not completed.
    async fn again(&self, id: &str) -> Result<String, ControlError> {
        let orig = self
            .supervisor
            .snapshot(id)
            .await
            .ok_or(ControlError::NotFound)?;
        if orig.state != State::Completed {
            return Err(denied("file.exists"));
        }
        self.supervisor.again(id).await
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

    async fn apply_stop_after(
        &self,
        id: &str,
        stop: bool,
        revision: u64,
    ) -> Result<u64, ControlError> {
        let next = revision.saturating_add(1);
        let event = Event::Changed {
            id: id.to_owned(),
            revision: next,
        };
        let updated = self
            .store
            .set_stop_queue_after(id, stop, next, &event)
            .await
            .map_err(kept)?;
        if !updated {
            return Err(ControlError::NotFound);
        }
        let _ = self.events.0.send(event);
        Ok(next)
    }

    /// Moves the finished file, then stores where it is. A store that cannot keep the new place
    /// gets the file back to the old one. Without a disk the move is not ready.
    async fn apply_target(&self, now: &Snapshot, wish: &Target) -> Result<u64, ControlError> {
        let (_, files) = self.placement.as_ref().ok_or_else(not_ready)?;
        let moved = placed::relocate(files, now, wish).await?;
        let next = now.revision.saturating_add(1);
        let event = Event::Changed {
            id: now.id.clone(),
            revision: next,
        };
        let stored = self
            .store
            .set_target(&now.id, &moved.target, &moved.name, (next, &event))
            .await;
        match stored {
            Ok(true) => {
                let _ = self.events.0.send(event);
                Ok(next)
            }
            Ok(false) => {
                placed::undo(files, &moved).await;
                Err(ControlError::NotFound)
            }
            Err(error) => {
                placed::undo(files, &moved).await;
                Err(kept(error))
            }
        }
    }

    async fn apply_group(
        &self,
        id: &str,
        group: Option<&str>,
        revision: u64,
    ) -> Result<(), ControlError> {
        let next = revision.saturating_add(1);
        let event = Event::Changed {
            id: id.to_owned(),
            revision: next,
        };
        let updated = self
            .store
            .set_group(id, group, next, &event)
            .await
            .map_err(kept)?;
        if !updated {
            return Err(ControlError::NotFound);
        }
        let _ = self.events.0.send(event);
        Ok(())
    }

    async fn apply_headers(
        &self,
        id: &str,
        desired: Desired,
        headers: Vec<(String, String)>,
    ) -> Result<(), ControlError> {
        let Some(state) = self.supervisor.set_headers(id, headers).await? else {
            return Ok(());
        };
        if state == State::Held {
            if desired != Desired::Running {
                self.supervisor.signal(id, 0, Signal::Start).await;
            }
            self.supervisor.signal(id, 0, Signal::Clear).await;
        } else {
            self.supervisor.signal(id, 0, Signal::Start).await;
        }
        Ok(())
    }
}

fn check_headers_state(state: State) -> Result<(), ControlError> {
    match state {
        State::Held | State::Paused => Ok(()),
        State::Completed => Err(denied("download.completed")),
        State::Running | State::Queued => Err(denied("download.running")),
        State::Failed => Err(denied("download.failed")),
    }
}

fn validate_patch(now: &Snapshot, patch: &Patch) -> Result<RequestPatch, ControlError> {
    let changes = match &patch.request {
        None => RequestPatch::default(),
        Some(request) => request_patch(&now.request, request).ok_or_else(not_ready)?,
    };
    if patch
        .plan
        .as_ref()
        .is_some_and(|plan| !only_connections_changed(&now.plan, plan))
        || (patch.plan.is_some()
            && (patch.request.is_some()
                || patch.group.is_some()
                || patch.target.is_some()
                || patch.urgent.is_some()))
        || (patch.target.is_some() && now.state != State::Completed)
    {
        return Err(not_ready());
    }
    if patch.urgent == Some(true) && now.state == State::Completed {
        return Err(denied("download.completed"));
    }
    if changes.headers.is_some() {
        check_headers_state(now.state)?;
    }
    Ok(changes)
}

fn only_connections_changed(current: &Plan, requested: &Plan) -> bool {
    current.bytes_per_sec == requested.bytes_per_sec
        && current.queue == requested.queue
        && current.priority == requested.priority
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
    async fn add(&self, mut new: New) -> Result<String, ControlError> {
        if on_existing_of(&new.request) == OnExisting::Replace
            && let Some(existing_id) = self.supervisor.duplicate_of(&new.request.link).await
        {
            return self.again(&existing_id).await;
        }
        if new.target.root.is_empty() {
            new.target.root = DEFAULT_ROOT.to_owned();
        }
        // Only a folder the user chose is remembered, not one a category chose.
        let chosen = new.target.folder.clone();
        let new = self.placed(new).await;
        let id = self.supervisor.add(new).await?;
        self.remember(&chosen).await;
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

    async fn hold_failed(&self, id: &str, reason: Failure) -> Result<(), ControlError> {
        self.supervisor.hold_failed(id, reason).await
    }

    async fn clear(&self, id: &str, code: &str) -> Result<(), ControlError> {
        let now = self.current(id, None).await?;
        if now.hold.is_some_and(|hold| hold.code == code) {
            self.supervisor.signal(id, 0, Signal::Clear).await;
        }
        Ok(())
    }

    /// The connection count, `group`, `urgent`, `Extras.stop_queue_after`, `headers` (for held or
    /// paused downloads) and `target` (for a completed download, which moves its file) are wired.
    /// Other plan choices cannot be changed while the supervisor holds the download, so a change
    /// of them is refused with `engine.not_ready` and nothing is done.
    async fn patch(
        &self,
        id: &str,
        patch: Patch,
        if_revision: Option<u64>,
    ) -> Result<(), ControlError> {
        let now = self.current(id, if_revision).await?;
        let changes = validate_patch(&now, &patch)?;
        if let Some(plan) = patch.plan {
            return self.supervisor.resize(id, plan.connections).await;
        }
        let mut revision = now.revision;
        if let Some(target) = &patch.target {
            revision = self.apply_target(&now, target).await?;
        }
        if let Some(stop) = changes.stop_queue_after {
            revision = self.apply_stop_after(id, stop, revision).await?;
        }
        if let Some(group) = patch.group {
            self.apply_group(id, group.as_deref(), revision).await?;
        }
        if let Some(headers) = changes.headers {
            self.apply_headers(id, now.desired, headers).await?;
        }
        match patch.urgent {
            Some(true) => self.supervisor.urgent(id).await,
            _ => Ok(()),
        }
    }

    /// Takes the download out of the supervisor and the store; the downloads that it paused as an
    /// urgent one start again. `files` says what happens to its file: `None` leaves it on the disk,
    /// `Trash` and `Delete` need the disk of the engine, else the answer is `engine.not_ready`
    /// before anything is done. A file that cannot go keeps the download in the list.
    async fn remove(
        &self,
        id: &str,
        files: Option<Removal>,
        if_revision: Option<u64>,
    ) -> Result<(), ControlError> {
        let now = self.current(id, if_revision).await?;
        if files.is_some() && self.placement.is_none() {
            return Err(not_ready());
        }
        let (snapshot, mark) = self
            .supervisor
            .forget(id)
            .await
            .ok_or(ControlError::NotFound)?;
        if let (Some(how), Some((_, disk))) = (files, &self.placement)
            && let Err(error) = placed::drop_files(disk, &now, how).await
        {
            // The file is still there, so the download stays under control.
            self.supervisor.adopt(snapshot, mark).await;
            return Err(error);
        }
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

    #[tokio::test]
    async fn an_id_has_26_characters_after_dl_and_is_new_every_time() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _) = commands(dir.path()).await;
        let a = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        let b = commands
            .add(new("https://h/b", Desired::Paused))
            .await
            .unwrap();
        assert!(a.starts_with("dl_"), "{a}");
        assert_eq!(a.len(), 29, "{a}");
        assert!(a[3..].bytes().all(|c| c.is_ascii_alphanumeric()));
        assert_ne!(a, b);
    }

    #[tokio::test]
    async fn patch_changes_only_the_connection_count_on_a_download() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _) = commands(dir.path()).await;
        let id = commands
            .add(new("https://h/a.bin", Desired::Paused))
            .await
            .unwrap();
        let before = commands.get(&id).await.unwrap();
        let plan = Plan {
            connections: Some(4),
            ..before.plan.clone()
        };

        commands
            .patch(
                &id,
                Patch {
                    plan: Some(plan),
                    ..Patch::default()
                },
                Some(before.revision),
            )
            .await
            .unwrap();

        assert_eq!(commands.get(&id).await.unwrap().plan.connections, Some(4));
    }

    #[tokio::test]
    async fn a_new_download_is_named_by_the_user_or_by_its_link() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _) = commands(dir.path()).await;
        let by_link_id = commands
            .add(new("https://h/dir/file.zip?x=1", Desired::Running))
            .await
            .unwrap();
        let by_link = commands.get(&by_link_id).await.unwrap();
        assert_eq!(by_link.name, "file.zip");
        assert_eq!((by_link.state, by_link.revision), (State::Queued, 1));
        assert_eq!(by_link.target.root, DEFAULT_ROOT);

        let mut own = new("https://h/x", Desired::Paused);
        own.target = Target {
            root: "other".into(),
            folder: "f".into(),
            name: Some("mine.bin".into()),
        };
        own.plan = Plan::default();
        let own_id = commands.add(own).await.unwrap();
        let stored = commands.get(&own_id).await.unwrap();
        assert_eq!(
            (stored.name.as_str(), stored.state, stored.done),
            ("mine.bin", State::Paused, 0)
        );
        assert_eq!(stored.target.root, "other");
    }

    #[tokio::test]
    async fn again_refuses_unknown_or_incomplete_and_redownloads_completed_ac2() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store) = commands(dir.path()).await;
        assert_eq!(
            commands.again("dl_missing").await,
            Err(ControlError::NotFound)
        );

        let id = commands
            .add(new("https://h/a.bin", Desired::Paused))
            .await
            .unwrap();
        assert_eq!(commands.again(&id).await, Err(denied("file.exists")));

        let mut done = store.one(&id).await.unwrap().unwrap();
        done.state = State::Completed;
        store.put(&done, None, None).await.unwrap();
        commands
            .adopt_stored(&DiskFiles::new(BTreeMap::new()))
            .await
            .unwrap();

        let fresh = commands.again(&id).await.unwrap();
        assert_ne!(fresh, id);
        let stored = commands.get(&fresh).await.unwrap();
        assert_eq!(stored.state, State::Queued);
        assert_eq!(on_existing_of(&stored.request), OnExisting::Replace);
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
                plan: Some(Plan {
                    bytes_per_sec: Some(1),
                    ..Plan::default()
                }),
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
    async fn patch_stop_queue_after_persists_and_survives_transitions_ac2() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _) = commands(dir.path()).await;
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        let current = commands.get(&id).await.unwrap();
        assert!(!crate::http::stop_queue_after_of(&current.request));

        let mut marked = current.request.clone();
        crate::http::set_stop_queue_after(&mut marked, true);
        let patch = Patch {
            request: Some(marked),
            ..Patch::default()
        };
        assert_eq!(commands.patch(&id, patch, Some(1)).await, Ok(()));
        let after = commands.get(&id).await.unwrap();
        assert!(crate::http::stop_queue_after_of(&after.request));
        assert_eq!(after.revision, 2);

        // State transitions preserve stop_queue_after.
        assert_eq!(commands.set(&id, Desired::Running, Some(2)).await, Ok(()));
        let queued = commands.get(&id).await.unwrap();
        assert_eq!(queued.state, State::Queued);
        assert!(crate::http::stop_queue_after_of(&queued.request));

        // Changing another extra field alongside stop_queue_after is still refused.
        let mut other_extra = queued.request.clone();
        other_extra.options.insert(
            "downloads".into(),
            serde_json::json!({ "extras": { "lane": "direct", "stop_queue_after": false } }),
        );
        let bad = Patch {
            request: Some(other_extra),
            ..Patch::default()
        };
        assert_eq!(commands.patch(&id, bad, None).await, Err(not_ready()));
        assert!(crate::http::stop_queue_after_of(
            &commands.get(&id).await.unwrap().request
        ));
    }

    #[tokio::test]
    async fn patch_group_sets_clears_and_survives_transitions() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _) = commands(dir.path()).await;
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();

        let assign = Patch {
            group: Some(Some("grp_1".into())),
            ..Patch::default()
        };
        assert_eq!(commands.patch(&id, assign, Some(1)).await, Ok(()));
        let after = commands.get(&id).await.unwrap();
        assert_eq!(after.group.as_deref(), Some("grp_1"));
        assert_eq!(after.revision, 2);

        // Stale revision is rejected.
        let stale = Patch {
            group: Some(None),
            ..Patch::default()
        };
        assert_eq!(
            commands.patch(&id, stale, Some(1)).await,
            Err(ControlError::Conflict { current: 2 })
        );

        // State transition preserves group_id and keeps revision monotonic.
        assert_eq!(commands.set(&id, Desired::Running, Some(2)).await, Ok(()));
        let queued = commands.get(&id).await.unwrap();
        assert_eq!(queued.state, State::Queued);
        assert_eq!(queued.group.as_deref(), Some("grp_1"));
        assert!(queued.revision >= 3, "revision={}", queued.revision);

        // Clear group_id.
        let clear = Patch {
            group: Some(None),
            ..Patch::default()
        };
        assert_eq!(
            commands.patch(&id, clear, Some(queued.revision)).await,
            Ok(())
        );
        assert_eq!(commands.get(&id).await.unwrap().group, None);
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
            group: Some(Some("grp_no".into())),
            urgent: Some(true),
            ..Patch::default()
        };
        let refused = commands.patch(&id, urgent, None).await;
        assert_eq!(refused, Err(denied("download.completed")));
        assert_eq!(commands.get(&id).await.unwrap().group, None);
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
        let other = Snapshot {
            id: "dl_00000000000000000000000099".into(),
            name: "b".into(),
            target: Target {
                root: DEFAULT_ROOT.into(),
                ..Target::default()
            },
            request: Request {
                link: "https://h/b".into(),
                ..Request::default()
            },
            desired: Desired::Paused,
            state: State::Paused,
            hold: None,
            paused_by: None,
            done: 0,
            size: None,
            owner: "local".into(),
            by: "user".into(),
            group: None,
            plan: Plan::default(),
            failure: None,
            added_at: now_ms(),
            revision: 1,
        };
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
        let failed = async {
            loop {
                let now = commands.get(&id).await.unwrap();
                if now.state == State::Failed {
                    return now;
                }
                tokio::task::yield_now().await;
            }
        }
        .await;
        let code = failed.failure.map(|failure| failure.code);
        assert_eq!(code.as_deref(), Some("source.unsupported"));
        commands.hold(&id, Failure::new("vpn.down")).await.unwrap();
    }

    #[tokio::test]
    async fn a_failed_download_is_held_in_one_step_and_a_second_hold_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store) = commands(dir.path()).await;
        let id = commands
            .add(new("https://h/a", Desired::Paused))
            .await
            .unwrap();
        let mut failed = store.one(&id).await.unwrap().unwrap();
        failed.state = State::Failed;
        failed.desired = Desired::Running;
        failed.failure = Some(Failure::new("source.refused"));
        store.put(&failed, None, None).await.unwrap();
        commands
            .adopt_stored(&DiskFiles::new(BTreeMap::new()))
            .await
            .unwrap();
        assert_eq!(commands.get(&id).await.unwrap().state, State::Failed);

        let why = Failure::new("source.human_check");
        assert_eq!(commands.hold_failed(&id, why.clone()).await, Ok(()));
        let held = commands.get(&id).await.unwrap();
        assert_eq!(held.state, State::Held);
        assert_eq!(held.hold, Some(why.clone()));
        assert_eq!(held.failure, None);

        assert_eq!(commands.hold_failed(&id, why).await, Ok(()));
        assert_eq!(commands.get(&id).await.unwrap().revision, held.revision);
        let gone = commands.hold_failed("dl_missing", Failure::new("x")).await;
        assert_eq!(gone, Err(ControlError::NotFound));
    }

    #[tokio::test]
    async fn patch_headers_accepts_held_or_paused_and_refuses_completed_running_and_failed() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store) = commands(dir.path()).await;

        // Held with Desired::Paused: patching headers sets headers, flips desired to Running, clears hold.
        let held_id = commands
            .add(new("https://h/held", Desired::Paused))
            .await
            .unwrap();
        let mut held = store.one(&held_id).await.unwrap().unwrap();
        held.state = State::Held;
        held.desired = Desired::Paused;
        held.hold = Some(Failure::new("source.human_check"));
        store.put(&held, None, None).await.unwrap();
        commands
            .adopt_stored(&DiskFiles::new(BTreeMap::new()))
            .await
            .unwrap();

        let mut updated = held.request.clone();
        updated.headers = vec![("Cookie".into(), "ok=1".into())];
        let patch = Patch {
            request: Some(updated),
            ..Patch::default()
        };
        assert_eq!(commands.patch(&held_id, patch, Some(1)).await, Ok(()));
        let after = commands.get(&held_id).await.unwrap();
        assert_eq!(after.state, State::Queued);
        assert_eq!(after.desired, Desired::Running);
        assert_eq!(after.hold, None);
        assert_eq!(after.request.headers, [("Cookie".into(), "ok=1".into())]);

        // Applying unchanged headers directly is a no-op and does not change revision or state.
        let before_noop = commands.get(&held_id).await.unwrap();
        assert_eq!(
            commands
                .apply_headers(&held_id, before_noop.desired, vec![])
                .await,
            Ok(())
        );
        assert_eq!(
            commands
                .apply_headers("dl_missing", Desired::Running, vec![])
                .await,
            Err(ControlError::NotFound)
        );
        assert_eq!(
            commands.get(&held_id).await.unwrap().revision,
            before_noop.revision
        );

        // Queued download accepts an unchanged request (omitting hidden Cookie) as a no-op.
        let mut same_q = after.request.clone();
        same_q.headers.clear();
        assert_eq!(
            commands
                .patch(
                    &held_id,
                    Patch {
                        request: Some(same_q),
                        ..Patch::default()
                    },
                    Some(after.revision),
                )
                .await,
            Ok(())
        );
        assert_eq!(
            commands.get(&held_id).await.unwrap().revision,
            after.revision
        );

        // Queued download refuses changed headers with download.running.
        let mut bad_q = after.request.clone();
        bad_q.headers = vec![("Cookie".into(), "nope=1".into())];
        assert_eq!(
            commands
                .patch(
                    &held_id,
                    Patch {
                        request: Some(bad_q),
                        ..Patch::default()
                    },
                    None,
                )
                .await,
            Err(denied("download.running"))
        );

        // Failed download refuses headers with download.failed and changes nothing.
        let failed_id = commands
            .add(new("https://h/failed", Desired::Paused))
            .await
            .unwrap();
        let mut failed = store.one(&failed_id).await.unwrap().unwrap();
        failed.state = State::Failed;
        store.put(&failed, None, None).await.unwrap();
        commands
            .adopt_stored(&DiskFiles::new(BTreeMap::new()))
            .await
            .unwrap();
        let mut failed_req = failed.request.clone();
        failed_req.headers = vec![("Cookie".into(), "nope=2".into())];
        assert_eq!(
            commands
                .patch(
                    &failed_id,
                    Patch {
                        request: Some(failed_req),
                        group: Some(Some("grp_no".into())),
                        ..Patch::default()
                    },
                    None,
                )
                .await,
            Err(denied("download.failed"))
        );
        assert_eq!(commands.get(&failed_id).await.unwrap().group, None);
    }

    /// Commands that have a disk: the folder `downloads` below `dir`.
    async fn commands_with_disk(
        dir: &std::path::Path,
    ) -> (Commands, Arc<SqliteDownloads>, std::path::PathBuf) {
        let (commands, store) = commands(dir).await;
        let root = dir.join("downloads");
        std::fs::create_dir_all(&root).unwrap();
        let files = Arc::new(DiskFiles::new(BTreeMap::from([(
            DEFAULT_ROOT.to_owned(),
            root.clone(),
        )])));
        let registry = Arc::new(RwLock::new(Registry::default()));
        (commands.with_placement(registry, files), store, root)
    }

    /// A completed download whose file is `name` in the download folder.
    async fn finished(
        commands: &Commands,
        store: &SqliteDownloads,
        root: &std::path::Path,
        name: &str,
    ) -> String {
        let mut wish = new(&format!("https://h/{name}"), Desired::Paused);
        wish.target.name = Some(name.to_owned());
        let id = commands.add(wish).await.unwrap();
        let mut done = store.one(&id).await.unwrap().unwrap();
        done.state = State::Completed;
        store.put(&done, None, None).await.unwrap();
        std::fs::write(root.join(name), name.as_bytes()).unwrap();
        id
    }

    #[tokio::test]
    async fn ac2_a_removal_keeps_trashes_or_deletes_the_file_as_asked() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store, root) = commands_with_disk(dir.path()).await;
        let a = finished(&commands, &store, &root, "a.bin").await;
        let b = finished(&commands, &store, &root, "b.bin").await;
        let c = finished(&commands, &store, &root, "c.bin").await;
        assert_eq!(commands.remove(&a, None, None).await, Ok(()));
        assert_eq!(
            commands.remove(&b, Some(Removal::Trash), None).await,
            Ok(())
        );
        assert_eq!(
            commands.remove(&c, Some(Removal::Delete), None).await,
            Ok(())
        );
        assert!(root.join("a.bin").is_file());
        assert!(!root.join("b.bin").exists());
        assert!(!root.join("c.bin").exists());
        for id in [a, b, c] {
            assert!(commands.get(&id).await.is_none());
        }
    }

    #[tokio::test]
    async fn ac2_an_unfinished_download_loses_its_unfinished_file_and_a_missing_file_is_no_error() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, _, root) = commands_with_disk(dir.path()).await;
        let mut wish = new("https://h/u.bin", Desired::Paused);
        wish.target.name = Some("u.bin".into());
        let id = commands.add(wish).await.unwrap();
        std::fs::write(root.join("u.bin.dang-tai"), b"half").unwrap();
        assert_eq!(
            commands.remove(&id, Some(Removal::Delete), None).await,
            Ok(())
        );
        assert!(!root.join("u.bin.dang-tai").exists());
        let again = commands
            .add(new("https://h/v.bin", Desired::Paused))
            .await
            .unwrap();
        assert_eq!(
            commands.remove(&again, Some(Removal::Trash), None).await,
            Ok(())
        );
        assert!(commands.get(&again).await.is_none());
    }

    #[tokio::test]
    async fn ac2_a_file_that_cannot_go_keeps_the_download_in_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store, root) = commands_with_disk(dir.path()).await;
        let id = finished(&commands, &store, &root, "d.bin").await;
        std::fs::remove_file(root.join("d.bin")).unwrap();
        std::fs::create_dir(root.join("d.bin")).unwrap();
        let refused = commands.remove(&id, Some(Removal::Delete), None).await;
        assert!(matches!(refused, Err(ControlError::Denied { .. })));
        assert!(commands.get(&id).await.is_some());
        assert_eq!(commands.supervisor.state(&id).await, Some(State::Paused));
    }

    fn to_folder(folder: &str, name: Option<&str>) -> Patch {
        Patch {
            target: Some(Target {
                root: String::new(),
                folder: folder.into(),
                name: name.map(str::to_owned),
            }),
            ..Patch::default()
        }
    }

    #[tokio::test]
    async fn ac3_a_move_on_the_same_disk_is_immediate_and_the_record_has_the_new_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store, root) = commands_with_disk(dir.path()).await;
        let id = finished(&commands, &store, &root, "a.bin").await;
        let mut heard = commands.events.0.subscribe();
        let began = std::time::Instant::now();
        let done = commands
            .patch(&id, to_folder("films/2027", None), None)
            .await;
        assert!(began.elapsed() < std::time::Duration::from_millis(100));
        assert_eq!(done, Ok(()));
        let now = commands.get(&id).await.unwrap();
        assert_eq!(now.target.folder, "films/2027");
        assert_eq!((now.name.as_str(), now.revision), ("a.bin", 2));
        assert!(root.join("films/2027/a.bin").is_file());
        assert!(!root.join("a.bin").exists());
        assert_eq!(
            heard.recv().await.unwrap(),
            Event::Changed { id, revision: 2 }
        );
    }

    #[tokio::test]
    async fn ac3_a_move_may_give_a_new_name_and_a_taken_name_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store, root) = commands_with_disk(dir.path()).await;
        let id = finished(&commands, &store, &root, "a.bin").await;
        finished(&commands, &store, &root, "t.bin").await;
        let taken = commands
            .patch(&id, to_folder("", Some("t.bin")), None)
            .await;
        assert_eq!(taken, Err(denied("file.exists")));
        assert_eq!(commands.get(&id).await.unwrap().revision, 1);
        assert!(root.join("a.bin").is_file());
        let renamed = commands
            .patch(&id, to_folder("x", Some("n.bin")), None)
            .await;
        assert_eq!(renamed, Ok(()));
        let now = commands.get(&id).await.unwrap();
        assert_eq!(now.name, "n.bin");
        assert_eq!(now.target.name.as_deref(), Some("n.bin"));
        assert!(root.join("x/n.bin").is_file());
    }

    #[tokio::test]
    async fn ac3_a_folder_outside_the_root_and_an_unfinished_download_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store, root) = commands_with_disk(dir.path()).await;
        let id = finished(&commands, &store, &root, "a.bin").await;
        let outside = commands.patch(&id, to_folder("../out", None), None).await;
        assert_eq!(outside, Err(denied("disk.outside")));
        let open = commands
            .add(new("https://h/o.bin", Desired::Paused))
            .await
            .unwrap();
        let busy = commands.patch(&open, to_folder("x", None), None).await;
        assert_eq!(busy, Err(not_ready()));
    }

    #[tokio::test]
    async fn ac3_a_store_that_cannot_keep_the_new_place_gets_the_file_back() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store, root) = commands_with_disk(dir.path()).await;
        let id = finished(&commands, &store, &root, "a.bin").await;
        let pool = xd_store_kit::open(&dir.path().join("engine.db"))
            .await
            .unwrap();
        pool.write(|tx| Ok(tx.execute("DROP TABLE library_search", [])?))
            .await
            .unwrap();
        let refused = commands.patch(&id, to_folder("y", None), None).await;
        assert!(matches!(refused, Err(ControlError::Denied { .. })));
        assert!(root.join("a.bin").is_file());
        assert!(!root.join("y/a.bin").exists());
        let now = commands.get(&id).await.unwrap();
        assert_eq!((now.target.folder.as_str(), now.revision), ("", 1));
    }

    #[tokio::test]
    async fn ac3_a_download_that_left_the_store_while_its_file_moved_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let (commands, store, root) = commands_with_disk(dir.path()).await;
        let id = finished(&commands, &store, &root, "a.bin").await;
        let row = commands.get(&id).await.unwrap();
        let event = Event::Removed { id: id.clone() };
        store.delete(&id, &event).await.unwrap();
        let lost = commands
            .apply_target(&row, &to_folder("z", None).target.unwrap())
            .await;
        assert_eq!(lost, Err(ControlError::NotFound));
        assert!(root.join("a.bin").is_file());
    }
}
