//! Switch, restart and stop a module while the engine runs.
//!
//! A module that is switched off takes the modules that need it along, and the downloads that
//! used its sources wait with `source.off` until a module that can load them is on again. A
//! module whose task panics is marked failed and started again after 1, 5 and 15 seconds; the
//! fourth crash within 60 seconds leaves it failed.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use axum::http::StatusCode;
use tokio::sync::RwLock;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use xd_api_kit::Problem;
use xd_core::control::{Failure, Query, State};
use xd_core::module::{Context, Module, Registry};

/// The reason of a download whose source is switched off.
pub const SOURCE_OFF: &str = "source.off";
/// The start of the reason of a module that crashed; the list of the modules turns it into
/// `module.crashed`.
pub const CRASHED: &str = "crashed";

/// Crashes older than this are forgotten.
const WINDOW: Duration = Duration::from_secs(60);
/// The wait before the first, second and third start again.
const DELAYS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(15),
];

/// Which downloads use which module, read before a module stops.
struct Census {
    /// The module that adds each source.
    owner: BTreeMap<String, &'static str>,
    /// Active downloads with the source that loads them.
    using: Vec<(String, String)>,
}

/// The modules of the engine as they can be switched while it runs.
pub struct Modules {
    registry: Arc<RwLock<Registry>>,
    crashes: Mutex<BTreeMap<&'static str, Vec<Instant>>>,
    all: Vec<Arc<dyn Module>>,
    cx: Context,
    me: Weak<Self>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Modules {
    /// `all`: every module of the engine, also those that are off, so that each can be started.
    /// `cx` is what a module that starts again is lent.
    #[must_use]
    pub fn new(
        registry: Arc<RwLock<Registry>>,
        all: Vec<Arc<dyn Module>>,
        cx: Context,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            registry,
            crashes: Mutex::new(BTreeMap::new()),
            all,
            cx,
            me: me.clone(),
        })
    }

    /// [`Modules::new`] for an engine whose modules have started: their tasks are watched.
    pub async fn started(
        registry: Arc<RwLock<Registry>>,
        all: Vec<Arc<dyn Module>>,
        cx: Context,
    ) -> Arc<Self> {
        let modules = Self::new(registry, all, cx);
        modules.watch_all().await;
        modules
    }

    /// Switches a module off or on and returns the ids that stopped, the modules that need it
    /// first. Switching on returns none: a module that was stopped only because it needs this
    /// one stays off until it is switched on itself.
    ///
    /// # Errors
    /// 404 `module.missing`.
    pub async fn switch(&self, id: &str, on: bool) -> Result<Vec<&'static str>, Problem> {
        let module = self
            .all
            .iter()
            .find(|m| m.manifest().id == id)
            .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "module.missing"))?;
        let id = module.manifest().id;
        locked(&self.crashes).remove(id);
        if !on {
            return Ok(self.stop(id).await);
        }
        let mut registry = self.registry.write().await;
        if !registry.manifests().any(|man| man.id == id) {
            registry.add(module.clone(), self.cx.clone()).await;
        }
        drop(registry);
        self.watch_all().await;
        self.release().await;
        Ok(Vec::new())
    }

    /// Looks after a task of a module: when it panics the module is marked failed and started
    /// again by the rule. A task that ends or is aborted is no crash.
    pub fn watch(&self, id: &'static str, task: JoinHandle<()>) {
        let me = self.me.upgrade().expect("a module list lives in an Arc");
        tokio::spawn(async move {
            if task.await.is_err_and(|error| error.is_panic()) {
                me.crashed(id).await;
            }
        });
    }

    /// Watches every task that the started modules declared and that nobody watches yet. Called
    /// when the engine has started its modules, and after each switch on or start again.
    pub async fn watch_all(&self) {
        let tasks = self.registry.write().await.take_tasks();
        for (id, task) in tasks {
            self.watch(id, task);
        }
    }

    /// Stops a module and those that need it; their downloads wait.
    async fn stop(&self, id: &'static str) -> Vec<&'static str> {
        let census = self.census().await;
        let gone = {
            let mut registry = self.registry.write().await;
            let gone = registry.stop(id).await;
            registry.failed.retain(|failed| failed.0 != id);
            gone
        };
        self.hold(&census, &gone).await;
        gone
    }

    /// The module panicked: it and the modules that need it stop, then it starts again if the
    /// rule allows.
    async fn crashed(&self, id: &'static str) {
        let census = self.census().await;
        let gone = {
            let mut registry = self.registry.write().await;
            let gone = registry.stop(id).await;
            if gone.is_empty() {
                // Switched off before the panic was seen.
                return;
            }
            let others = gone.iter().filter(|other| **other != id);
            let needing: Vec<_> = others
                .map(|other| (*other, format!("needs {id}")))
                .collect();
            registry.failed.extend(needing);
            registry
                .failed
                .push((id, format!("{CRASHED}: a task panicked")));
            gone
        };
        self.hold(&census, &gone).await;
        if let Some(wait) = self.next_wait(id) {
            tokio::time::sleep(wait).await;
            self.restart(id, &gone).await;
        }
    }

    /// The wait before the next start, or none when the module crashed too often.
    fn next_wait(&self, id: &'static str) -> Option<Duration> {
        let now = Instant::now();
        let mut all = locked(&self.crashes);
        let times = all.entry(id).or_default();
        times.retain(|at| now.duration_since(*at) < WINDOW);
        times.push(now);
        DELAYS.get(times.len() - 1).copied()
    }

    /// Starts the modules that stopped with `id`, the one that is needed first. Does nothing
    /// when somebody switched the module in the meantime.
    async fn restart(&self, id: &'static str, gone: &[&'static str]) {
        let mut registry = self.registry.write().await;
        let waiting = registry
            .failed
            .iter()
            .any(|failed| failed.0 == id && failed.1.starts_with(CRASHED));
        if !waiting {
            return;
        }
        let modules = gone
            .iter()
            .rev()
            .filter_map(|other| self.all.iter().find(|m| m.manifest().id == *other));
        for module in modules {
            registry.add(module.clone(), self.cx.clone()).await;
        }
        drop(registry);
        self.watch_all().await;
        self.release().await;
    }

    /// Every download in these states, page after page.
    async fn listed(&self, states: Vec<State>) -> Vec<xd_core::control::Snapshot> {
        let mut query = Query {
            states,
            limit: 500,
            ..Query::default()
        };
        let mut found = Vec::new();
        loop {
            let page = self.cx.downloads.list(query.clone()).await;
            found.extend(page.items);
            match page.next {
                Some(next) => query.after = Some(next),
                None => return found,
            }
        }
    }

    async fn census(&self) -> Census {
        let active = self.listed(vec![State::Queued, State::Running]).await;
        let registry = self.registry.read().await;
        let sources = registry.manifests().zip(registry.adds());
        let owner = sources
            .flat_map(|(man, adds)| {
                adds.sources
                    .iter()
                    .map(move |s| (s.id().to_owned(), man.id))
            })
            .collect();
        let using = active
            .into_iter()
            .filter_map(|d| {
                let source = registry.source(&d.request).ok()?;
                Some((d.id, source.id().to_owned()))
            })
            .collect();
        Census { owner, using }
    }

    /// The downloads that used a source of a module that stopped wait with `source.off`.
    async fn hold(&self, census: &Census, gone: &[&'static str]) {
        for (download, source) in &census.using {
            let module = census.owner.get(source).filter(|m| gone.contains(m));
            if let Some(module) = module {
                let reason = Failure::new(SOURCE_OFF).with("module", module);
                // A download that was removed in the meantime needs no reason.
                let _ = self.cx.downloads.hold(download, reason).await;
            }
        }
    }

    /// The downloads that wait with `source.off` and have a source again go on.
    async fn release(&self) {
        let held = self.listed(vec![State::Held]).await;
        let registry = self.registry.read().await;
        let ready: Vec<_> = held
            .into_iter()
            .filter(|d| d.hold.as_ref().is_some_and(|hold| hold.code == SOURCE_OFF))
            .filter(|d| registry.source(&d.request).is_ok())
            .map(|d| d.id)
            .collect();
        drop(registry);
        for download in ready {
            // A download that was removed in the meantime needs no release.
            let _ = self.cx.downloads.clear(&download, SOURCE_OFF).await;
        }
    }
}

/// What the tests of the switch and of its route share.
#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use async_trait::async_trait;
    use tokio::sync::broadcast;
    use xd_core::control::{
        ControlError, Desired, Downloads, Events, New, Page, Patch, Plan, Snapshot, Target,
    };
    use xd_core::files::Removal;
    use xd_core::module::{Contributions, Manifest, ModuleError};
    use xd_core::source::Request;

    use super::*;

    /// A module that adds nothing; it can need others, fail to start or count its stops.
    pub(crate) struct Plain {
        pub(crate) id: &'static str,
        pub(crate) needs: &'static [&'static str],
        pub(crate) fail: bool,
        pub(crate) stops: AtomicU32,
    }

    pub(crate) fn plain(id: &'static str, needs: &'static [&'static str]) -> Plain {
        Plain {
            id,
            needs,
            fail: false,
            stops: AtomicU32::new(0),
        }
    }

    #[async_trait]
    impl Module for Plain {
        fn manifest(&self) -> Manifest {
            Manifest {
                id: self.id,
                requires: self.needs,
                capabilities: &[],
                settings_schema: "{}",
            }
        }

        async fn start(&self, _cx: Context) -> Result<Contributions, ModuleError> {
            if self.fail {
                return Err(ModuleError("no luck".into()));
            }
            Ok(Contributions::default())
        }

        async fn stop(&self) {
            self.stops.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// A module with one task that panics soon after each of its first `crashes` starts. Later
    /// starts leave the task running.
    pub(crate) struct Crashy {
        pub(crate) crashes: u32,
        pub(crate) starts: AtomicU32,
    }

    pub(crate) fn crashy(crashes: u32) -> Arc<Crashy> {
        Arc::new(Crashy {
            crashes,
            starts: AtomicU32::new(0),
        })
    }

    #[async_trait]
    impl Module for Crashy {
        fn manifest(&self) -> Manifest {
            plain("crashy", &[]).manifest()
        }

        async fn start(&self, _cx: Context) -> Result<Contributions, ModuleError> {
            let start = self.starts.fetch_add(1, Ordering::SeqCst) + 1;
            let crash = start <= self.crashes;
            let task = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(10)).await;
                assert!(!crash, "the task crashed");
                std::future::pending::<()>().await;
            });
            Ok(Contributions {
                tasks: vec![task],
                ..Contributions::default()
            })
        }
    }

    /// The downloads of a test, in memory; a list comes in pages of two.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub(crate) all: Mutex<Vec<Snapshot>>,
        /// Hold and clear find no download, as when it was removed after the list was read.
        pub(crate) vanish: AtomicBool,
    }

    impl Fake {
        pub(crate) fn add(&self, link: &str) -> String {
            let mut all = locked(&self.all);
            let id = format!("dl_{}", all.len());
            all.push(Snapshot {
                id: id.clone(),
                name: id.clone(),
                target: Target::default(),
                request: Request {
                    link: link.into(),
                    ..Request::default()
                },
                desired: Desired::Running,
                state: State::Queued,
                hold: None,
                paused_by: None,
                done: 0,
                size: None,
                owner: "local".into(),
                by: "user".into(),
                group: None,
                plan: Plan::default(),
                failure: None,
                added_at: 0,
                revision: 1,
            });
            id
        }

        fn with(&self, id: &str, change: impl FnOnce(&mut Snapshot)) -> Result<(), ControlError> {
            let mut all = locked(&self.all);
            let found = all
                .iter_mut()
                .find(|s| s.id == id && !self.vanish.load(Ordering::SeqCst));
            found.map(change).ok_or(ControlError::NotFound)
        }

        pub(crate) fn state(&self, id: &str) -> (State, Option<String>) {
            let all = locked(&self.all);
            let one = all.iter().find(|s| s.id == id).expect("it exists");
            (one.state, one.hold.as_ref().map(|h| h.code.clone()))
        }
    }

    #[async_trait]
    impl Downloads for Fake {
        async fn add(&self, _: New) -> Result<String, ControlError> {
            Err(ControlError::NotFound)
        }
        async fn set(&self, _: &str, _: Desired, _: Option<u64>) -> Result<(), ControlError> {
            Err(ControlError::NotFound)
        }
        async fn hold(&self, id: &str, reason: Failure) -> Result<(), ControlError> {
            self.with(id, |one| {
                one.state = State::Held;
                one.hold = Some(reason);
            })
        }
        async fn clear(&self, id: &str, code: &str) -> Result<(), ControlError> {
            self.with(id, |one| {
                if one.hold.as_ref().is_some_and(|h| h.code == code) {
                    one.state = State::Queued;
                    one.hold = None;
                }
            })
        }
        async fn patch(&self, _id: &str, _p: Patch, _r: Option<u64>) -> Result<(), ControlError> {
            Err(ControlError::NotFound)
        }
        async fn remove(
            &self,
            _id: &str,
            _files: Option<Removal>,
            _read: Option<u64>,
        ) -> Result<(), ControlError> {
            Err(ControlError::NotFound)
        }
        async fn get(&self, id: &str) -> Option<Snapshot> {
            locked(&self.all).iter().find(|s| s.id == id).cloned()
        }
        async fn list(&self, query: Query) -> Page {
            let from: usize = query.after.as_deref().map_or(0, |a| a.parse().unwrap());
            let all = locked(&self.all);
            let wanted: Vec<_> = all
                .iter()
                .filter(|s| query.states.contains(&s.state))
                .collect();
            let items: Vec<_> = wanted
                .iter()
                .skip(from)
                .take(2)
                .map(|s| (*s).clone())
                .collect();
            let next = (from + 2 < wanted.len()).then(|| (from + 2).to_string());
            Page { items, next }
        }
    }

    /// The modules `http` (the real one), `video` that needs it and `other`, started, with the
    /// downloads of the test.
    pub(crate) struct Rig {
        pub(crate) modules: Arc<Modules>,
        pub(crate) registry: Arc<RwLock<Registry>>,
        pub(crate) fake: Arc<Fake>,
        pub(crate) all: Vec<Arc<dyn Module>>,
    }

    pub(crate) async fn rig_with(extra: Vec<Arc<dyn Module>>) -> Rig {
        let (mut cx, _settings) = crate::test_context(&Events(broadcast::channel(4).0));
        let fake = Arc::new(Fake::default());
        cx.downloads = fake.clone();
        let mut all: Vec<Arc<dyn Module>> = vec![
            Arc::new(crate::web::HttpModule),
            Arc::new(plain("video", &["http"])),
            Arc::new(plain("other", &[])),
        ];
        all.extend(extra);
        let started = Registry::start(all.clone(), cx.clone()).await;
        let registry = Arc::new(RwLock::new(started));
        let modules = Modules::started(registry.clone(), all.clone(), cx).await;
        Rig {
            modules,
            registry,
            fake,
            all,
        }
    }

    pub(crate) async fn rig() -> Rig {
        rig_with(Vec::new()).await
    }

    impl Rig {
        pub(crate) async fn up(&self) -> Vec<&'static str> {
            let registry = self.registry.read().await;
            registry.manifests().map(|m| m.id).collect()
        }

        pub(crate) async fn failed(&self) -> Vec<(&'static str, String)> {
            self.registry.read().await.failed.clone()
        }
    }

    async fn pause(millis: u64) {
        tokio::time::sleep(Duration::from_millis(millis)).await;
    }

    async fn crash(rig: &Rig, id: &'static str) {
        let task = tokio::spawn(async { panic!("the task crashed") });
        rig.modules.watch(id, task);
        pause(100).await;
    }

    #[tokio::test]
    async fn a_module_that_others_need_stops_after_them_and_names_them() {
        let rig = rig().await;
        let stopped = rig.modules.switch("http", false).await.unwrap();
        assert_eq!(stopped, vec!["video", "http"]);
        assert_eq!(rig.up().await, vec!["other"]);
    }

    #[tokio::test]
    async fn a_module_that_nobody_needs_stops_alone_and_stops_once() {
        let rig = rig().await;
        assert_eq!(rig.modules.switch("video", false).await.unwrap(), ["video"]);
        assert!(rig.modules.switch("video", false).await.unwrap().is_empty());
        assert_eq!(rig.up().await, vec!["http", "other"]);
    }

    #[tokio::test]
    async fn an_unknown_module_is_missing() {
        let rig = rig().await;
        let problem = rig.modules.switch("nothing", true).await.unwrap_err();
        assert_eq!(problem.status, StatusCode::NOT_FOUND);
        assert_eq!(problem.code, "module.missing");
    }

    #[tokio::test]
    async fn a_module_that_is_off_starts_and_one_that_runs_stays() {
        let rig = rig().await;
        rig.modules.switch("video", false).await.unwrap();
        assert!(rig.modules.switch("video", true).await.unwrap().is_empty());
        assert_eq!(rig.up().await, vec!["http", "other", "video"]);
        assert!(rig.modules.switch("video", true).await.unwrap().is_empty());
        assert_eq!(rig.up().await, vec!["http", "other", "video"]);
        assert!(rig.failed().await.is_empty());
    }

    #[tokio::test]
    async fn a_module_that_stopped_only_because_it_needs_another_stays_off() {
        let rig = rig().await;
        rig.modules.switch("http", false).await.unwrap();
        rig.modules.switch("http", true).await.unwrap();
        assert_eq!(rig.up().await, vec!["other", "http"]);
        rig.modules.switch("video", true).await.unwrap();
        assert_eq!(rig.up().await, vec!["other", "http", "video"]);
    }

    #[tokio::test]
    async fn a_module_that_needs_one_that_is_off_does_not_start() {
        let rig = rig().await;
        rig.modules.switch("http", false).await.unwrap();
        rig.modules.switch("video", true).await.unwrap();
        assert_eq!(rig.failed().await, vec![("video", "needs http".to_owned())]);
    }

    #[tokio::test]
    async fn the_downloads_of_a_source_that_is_off_wait_and_go_on_when_it_is_on() {
        let rig = rig().await;
        let (first, second, third) = (
            rig.fake.add("http://h/a"),
            rig.fake.add("https://h/b"),
            rig.fake.add("http://h/c"),
        );
        let nobody = rig.fake.add("magnet:?x=1");
        rig.modules.switch("http", false).await.unwrap();
        for id in [&first, &second, &third] {
            let held = (State::Held, Some("source.off".to_owned()));
            assert_eq!(rig.fake.state(id), held);
        }
        assert_eq!(rig.fake.state(&nobody), (State::Queued, None));
        rig.modules.switch("http", true).await.unwrap();
        for id in [&first, &second, &third] {
            assert_eq!(rig.fake.state(id), (State::Queued, None));
        }
    }

    #[tokio::test]
    async fn a_hold_of_another_reason_stays_and_a_source_that_is_still_off_keeps_it() {
        let rig = rig().await;
        let other = rig.fake.add("http://h/a");
        let off = rig.fake.add("http://h/b");
        rig.fake
            .hold(&other, Failure::new("vpn.down"))
            .await
            .unwrap();
        rig.modules.switch("http", false).await.unwrap();
        rig.modules.switch("other", true).await.unwrap();
        let hold = |id: &str| rig.fake.state(id).1;
        assert_eq!(hold(&other).as_deref(), Some("vpn.down"));
        assert_eq!(hold(&off).as_deref(), Some("source.off"));
        rig.modules.switch("http", true).await.unwrap();
        assert_eq!(hold(&other).as_deref(), Some("vpn.down"));
        assert_eq!(hold(&off), None);
    }

    #[tokio::test]
    async fn a_download_that_vanished_is_left_alone() {
        let rig = rig().await;
        let id = rig.fake.add("http://h/a");
        rig.fake.vanish.store(true, Ordering::SeqCst);
        assert_eq!(rig.modules.switch("http", false).await.unwrap().len(), 2);
        rig.fake.vanish.store(false, Ordering::SeqCst);
        assert_eq!(rig.fake.state(&id), (State::Queued, None));
        rig.fake.hold(&id, Failure::new(SOURCE_OFF)).await.unwrap();
        rig.fake.vanish.store(true, Ordering::SeqCst);
        rig.modules.switch("http", true).await.unwrap();
        rig.fake.vanish.store(false, Ordering::SeqCst);
        assert_eq!(rig.fake.state(&id).0, State::Held);
    }

    #[tokio::test]
    async fn the_downloads_of_a_test_say_what_the_switch_does_not_use() {
        let fake = Fake::default();
        let id = fake.add("http://h/a");
        let gone = Err(ControlError::NotFound);
        let added = Downloads::add(&fake, New::default()).await;
        assert_eq!(added, Err(ControlError::NotFound));
        assert_eq!(fake.set(&id, Desired::Paused, None).await, gone);
        assert_eq!(fake.patch(&id, Patch::default(), None).await, gone);
        assert_eq!(fake.remove(&id, None, None).await, gone);
        assert_eq!(fake.get(&id).await.unwrap().id, id);
        assert!(fake.get("none").await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn the_task_of_a_started_module_that_panics_starts_the_module_again() {
        let crashy = crashy(1);
        let rig = rig_with(vec![crashy.clone()]).await;
        let download = rig.fake.add("http://h/a");
        assert!(rig.up().await.contains(&"crashy"));
        pause(100).await;
        assert!(!rig.up().await.contains(&"crashy"));
        assert!(crashed_reason(&rig.failed().await, "crashy"));
        assert_eq!(rig.fake.state(&download), (State::Queued, None));
        pause(1000).await;
        assert!(rig.up().await.contains(&"crashy"));
        assert!(rig.failed().await.is_empty());
        assert_eq!(crashy.starts.load(Ordering::SeqCst), 2);
        // The task of the second start is watched too and stays alive.
        pause(10_000).await;
        assert!(rig.up().await.contains(&"crashy"));
    }

    #[tokio::test(start_paused = true)]
    async fn the_task_of_a_module_that_is_switched_on_is_watched() {
        let crashy = crashy(2);
        let rig = rig_with(vec![crashy.clone()]).await;
        rig.modules.switch("crashy", false).await.unwrap();
        pause(5000).await;
        assert!(!rig.up().await.contains(&"crashy"));
        assert_eq!(crashy.starts.load(Ordering::SeqCst), 1);
        rig.modules.switch("crashy", true).await.unwrap();
        pause(100).await;
        assert!(crashed_reason(&rig.failed().await, "crashy"));
        pause(1000).await;
        assert!(rig.up().await.contains(&"crashy"));
    }

    fn crashed_reason(failed: &[(&'static str, String)], id: &str) -> bool {
        failed.iter().any(|f| f.0 == id && f.1.starts_with(CRASHED))
    }

    #[tokio::test(start_paused = true)]
    async fn a_module_that_panics_is_failed_and_starts_again_after_one_second() {
        let rig = rig().await;
        crash(&rig, "other").await;
        assert_eq!(rig.up().await, vec!["http", "video"]);
        assert!(crashed_reason(&rig.failed().await, "other"));
        pause(1000).await;
        assert_eq!(rig.up().await, vec!["http", "video", "other"]);
        assert!(rig.failed().await.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn the_waits_are_one_five_and_fifteen_seconds_and_the_fourth_crash_stays() {
        let rig = rig().await;
        for wait in [1000, 5000, 15000] {
            crash(&rig, "other").await;
            assert_eq!(rig.up().await, vec!["http", "video"]);
            pause(wait - 200).await;
            assert_eq!(rig.up().await, vec!["http", "video"]);
            pause(300).await;
            assert_eq!(rig.up().await, vec!["http", "video", "other"]);
        }
        crash(&rig, "other").await;
        pause(60_000).await;
        assert_eq!(rig.up().await, vec!["http", "video"]);
        assert!(crashed_reason(&rig.failed().await, "other"));
    }

    #[tokio::test(start_paused = true)]
    async fn crashes_older_than_a_minute_are_forgotten() {
        let rig = rig().await;
        for _ in 0..3 {
            crash(&rig, "other").await;
            pause(15_000).await;
        }
        pause(60_000).await;
        crash(&rig, "other").await;
        pause(1000).await;
        assert!(rig.up().await.contains(&"other"));
    }

    #[tokio::test(start_paused = true)]
    async fn the_modules_that_need_a_crashed_one_stop_and_start_again_with_it() {
        let rig = rig().await;
        let download = rig.fake.add("http://h/a");
        let other = rig.fake.add("magnet:?x=1");
        crash(&rig, "http").await;
        assert_eq!(rig.up().await, vec!["other"]);
        let failed = rig.failed().await;
        assert!(crashed_reason(&failed, "http"));
        assert!(failed.contains(&("video", "needs http".to_owned())));
        assert_eq!(rig.fake.state(&download).1.as_deref(), Some("source.off"));
        assert_eq!(rig.fake.state(&other), (State::Queued, None));
        pause(1000).await;
        assert_eq!(rig.up().await, vec!["other", "http", "video"]);
        assert!(rig.failed().await.is_empty());
        assert_eq!(rig.fake.state(&download), (State::Queued, None));
    }

    #[tokio::test(start_paused = true)]
    async fn a_module_that_was_switched_off_while_it_waited_does_not_start_again() {
        let rig = rig().await;
        crash(&rig, "other").await;
        assert!(rig.modules.switch("other", false).await.unwrap().is_empty());
        pause(5000).await;
        assert_eq!(rig.up().await, vec!["http", "video"]);
        assert!(rig.failed().await.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_panic_of_a_module_that_is_off_changes_nothing() {
        let rig = rig().await;
        rig.modules.switch("other", false).await.unwrap();
        crash(&rig, "other").await;
        pause(5000).await;
        assert_eq!(rig.up().await, vec!["http", "video"]);
        assert!(rig.failed().await.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_task_that_ends_or_is_stopped_is_no_crash() {
        let rig = rig().await;
        rig.modules.watch("other", tokio::spawn(async {}));
        let sleeper = tokio::spawn(std::future::pending());
        sleeper.abort();
        rig.modules.watch("other", sleeper);
        pause(100).await;
        assert_eq!(rig.up().await, vec!["http", "other", "video"]);
        assert!(rig.failed().await.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_that_fails_again_is_not_repeated() {
        let bad = Plain {
            fail: true,
            ..plain("bad", &[])
        };
        let rig = rig_with(vec![Arc::new(bad)]).await;
        assert_eq!(rig.failed().await, vec![("bad", "no luck".to_owned())]);
        rig.modules.switch("bad", true).await.unwrap();
        assert_eq!(rig.failed().await, vec![("bad", "no luck".to_owned())]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_module_that_fails_to_start_again_after_a_crash_stays_failed() {
        let flaky = Arc::new(Flaky(AtomicU32::new(0)));
        let rig = rig_with(vec![flaky]).await;
        crash(&rig, "flaky").await;
        pause(1000).await;
        let failed = rig.failed().await;
        assert_eq!(failed, vec![("flaky", "no luck".to_owned())]);
        pause(60_000).await;
        assert_eq!(rig.failed().await, failed);
    }

    /// Starts the first time and fails afterwards.
    struct Flaky(AtomicU32);

    #[async_trait]
    impl Module for Flaky {
        fn manifest(&self) -> Manifest {
            plain("flaky", &[]).manifest()
        }

        async fn start(&self, _cx: Context) -> Result<Contributions, ModuleError> {
            match self.0.fetch_add(1, Ordering::SeqCst) {
                0 => Ok(Contributions::default()),
                _ => Err(ModuleError("no luck".into())),
            }
        }
    }
}
