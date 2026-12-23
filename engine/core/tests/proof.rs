#![cfg(test)]
use async_trait::async_trait;
use bytes::Bytes;
use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{broadcast, watch};
use xd_core::{control::*, lane::*, module::*, source::*};

#[derive(Clone)]
struct NoLane;
struct One<T>(T);
#[async_trait]
impl<T: Lane + Clone + 'static> Lanes for One<T> {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        vec![Arc::new(self.0.clone())]
    }
    async fn changed(&self) {
        std::future::pending().await
    }
}

#[async_trait]
impl Lane for NoLane {
    fn id(&self) -> &str {
        "none"
    }
    async fn lookup(&self, _: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
        Err(LaneError::Refused)
    }
    async fn connect(&self, _: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Refused)
    }
}
#[derive(Default)]
struct Fake(Mutex<HashMap<String, (Request, Desired)>>);
#[async_trait]
impl Downloads for Fake {
    async fn add(&self, n: New) -> Result<String, ControlError> {
        let mut m = self.0.lock().unwrap();
        let id = format!("dl_{}", m.len());
        m.insert(id.clone(), (n.request, n.desired));
        Ok(id)
    }
    async fn hold(&self, _: &str, _: Failure) -> Result<(), ControlError> {
        unreachable!()
    }
    async fn clear(&self, _: &str, _: &str) -> Result<(), ControlError> {
        unreachable!()
    }
    async fn set(&self, id: &str, d: Desired, _: Option<u64>) -> Result<(), ControlError> {
        self.0
            .lock()
            .unwrap()
            .get_mut(id)
            .map(|x| x.1 = d)
            .ok_or(ControlError::NotFound)
    }
    async fn patch(&self, _: &str, _: Patch, _: Option<u64>) -> Result<(), ControlError> {
        unreachable!()
    }
    async fn remove(
        &self,
        _: &str,
        _: Option<xd_core::files::Removal>,
        _: Option<u64>,
    ) -> Result<(), ControlError> {
        unreachable!()
    }
    async fn get(&self, _: &str) -> Option<Snapshot> {
        None
    }
    async fn list(&self, _: Query) -> Page {
        Page {
            items: vec![],
            next: None,
        }
    }
}
fn cx() -> (Context, Arc<Fake>, watch::Sender<serde_json::Value>) {
    let (tx, rx) = watch::channel(serde_json::json!({}));
    let f = Arc::new(Fake::default());
    (
        Context {
            events: Events(broadcast::channel(64).0),
            downloads: f.clone(),
            secrets: Arc::new(NoSecrets),
            files: Arc::new(NoFiles),
            settings: rx,
        },
        f,
        tx,
    )
}
struct NoFiles;
#[async_trait]
impl xd_core::files::Files for NoFiles {
    async fn create(
        &self,
        _: &xd_core::files::Place,
        _: Option<u64>,
    ) -> Result<Box<dyn xd_core::files::FileHandle>, Failure> {
        Err(Failure::new("disk.denied"))
    }
    async fn open(
        &self,
        _: &xd_core::files::Place,
    ) -> Result<Box<dyn xd_core::files::FileHandle>, Failure> {
        Err(Failure::new("disk.denied"))
    }
    async fn publish(
        &self,
        _: &xd_core::files::Place,
        _: &xd_core::files::Place,
        _: xd_core::files::OnExisting,
    ) -> Result<xd_core::files::Place, Failure> {
        Err(Failure::new("disk.denied"))
    }
    async fn remove(
        &self,
        _: &xd_core::files::Place,
        _: xd_core::files::Removal,
    ) -> Result<(), Failure> {
        Err(Failure::new("disk.denied"))
    }
    async fn free(&self, _: &str) -> Result<u64, Failure> {
        Ok(0)
    }
}
struct NoSecrets;
#[async_trait]
impl Secrets for NoSecrets {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        Err(SecretError::Missing)
    }
    async fn put(&self, n: &str, _: Secret) -> Result<String, SecretError> {
        Ok(n.into())
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Ok(())
    }
}
fn link(l: &str) -> Request {
    Request {
        link: l.into(),
        ..Default::default()
    }
}
struct Proto(&'static str, fn(&str) -> Fit);
#[async_trait]
impl Source for Proto {
    fn id(&self) -> &str {
        self.0
    }
    fn fit(&self, r: &Request) -> Fit {
        (self.1)(&r.link)
    }
    async fn probe(&self, r: &Request, _: &dyn Lane) -> Result<Probe, SourceError> {
        if self.0 == "http" && !r.headers.iter().any(|h| h.0 == "cookie") {
            return Err(SourceError::AuthRequired);
        }
        Ok(Probe {
            items: vec![Item {
                name: "f".into(),
                size: Some(4),
                validator: None,
                modified: None,
                content_type: None,
                digests: vec![],
                mirrors: vec![link("https://m1"), link("https://m2")],
            }],
            resumable: true,
        })
    }
    fn transfer(&self) -> Transfer<'_> {
        Transfer::Managed(self)
    }
}
#[async_trait]
impl RangedSource for Proto {
    async fn open(
        &self,
        _: &Request,
        _: &Item,
        _: Range<u64>,
        _: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        Err(SourceError::Changed)
    }
}
#[async_trait]
impl ManagedSource for Proto {
    async fn run(
        &self,
        _: &Request,
        _: &dyn Lanes,
        mut cx: Managed<'_>,
    ) -> Result<(), SourceError> {
        let mut at = 0u64;
        loop {
            tokio::select! { _ = cx.stop.wait() => return Ok(()), n = cx.budget.take(65536) => { cx.ws.write_at(0, at, Bytes::from(vec![0; n as usize])).await?; at += n as u64; } }
        }
    }
}
type Start = fn(&Context) -> Result<Contributions, ModuleError>;
struct M(&'static str, &'static [&'static str], Start);
#[async_trait]
impl Module for M {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: self.0,
            requires: self.1,
            capabilities: &[],
            settings_schema: "{}",
        }
    }
    async fn start(&self, cx: Context) -> Result<Contributions, ModuleError> {
        (self.2)(&cx)
    }
}
fn http(_: &Context) -> Result<Contributions, ModuleError> {
    Ok(Contributions {
        sources: vec![Arc::new(Proto("http", |l| {
            if l.starts_with("https://") {
                Fit::Generic
            } else {
                Fit::No
            }
        }))],
        ..Default::default()
    })
}
fn hls(_: &Context) -> Result<Contributions, ModuleError> {
    Ok(Contributions {
        sources: vec![Arc::new(Proto("hls", |l| {
            if l.contains(".m3u8") {
                Fit::Exact
            } else {
                Fit::No
            }
        }))],
        ..Default::default()
    })
}

#[tokio::test]
async fn best_fit_wins_in_any_order() {
    for flip in [false, true] {
        let mut v: Vec<Arc<dyn Module>> =
            vec![Arc::new(M("http", &[], http)), Arc::new(M("hls", &[], hls))];
        if flip {
            v.reverse();
        }
        let r = Registry::start(v, cx().0).await;
        assert_eq!(r.source(&link("https://x/a.m3u8")).unwrap().id(), "hls");
        assert_eq!(r.source(&link("https://x/a.iso")).unwrap().id(), "http");
    }
}
#[tokio::test]
async fn cookies_reach_the_source_and_mirrors_come_back() {
    let r = Registry::start(vec![Arc::new(M("http", &[], http))], cx().0).await;
    let mut q = link("https://x/a.iso");
    let s = r.source(&q).unwrap();
    assert!(matches!(
        s.probe(&q, &NoLane).await,
        Err(SourceError::AuthRequired)
    ));
    q.headers.push(("cookie".into(), "a=1".into()));
    assert_eq!(
        s.probe(&q, &NoLane).await.unwrap().items[0].mirrors.len(),
        2
    );
}
#[tokio::test]
async fn a_crashed_module_leaves_the_rest_running() {
    let v: Vec<Arc<dyn Module>> = vec![
        Arc::new(M("bad", &[], |_| panic!("boom"))),
        Arc::new(M("err", &[], |_| Err(ModuleError("no disk".into())))),
        Arc::new(M("needs_bad", &["bad"], http)),
        Arc::new(M("http", &[], http)),
    ];
    let r = Registry::start(v, cx().0).await;
    assert_eq!(
        r.failed.iter().map(|f| f.0).collect::<Vec<_>>(),
        ["bad", "err", "needs_bad"]
    );
    assert_eq!(r.adds().map(|a| a.sources.len()).sum::<usize>(), 1);
}
#[tokio::test]
async fn a_feature_commands_a_download() {
    let (c, f, _tx) = cx();
    let id = c
        .downloads
        .add(New {
            request: link("https://x"),
            ..Default::default()
        })
        .await
        .unwrap();
    let sched = c.clone();
    let i = id.clone();
    tokio::spawn(async move { sched.downloads.set(&i, Desired::Paused, None).await })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(f.0.lock().unwrap()[&id].1, Desired::Paused);
    assert_eq!(
        c.downloads.set("nope", Desired::Paused, None).await,
        Err(ControlError::NotFound)
    );
}
#[tokio::test]
async fn settings_change_without_restart() {
    let (mut c, _f, tx) = cx();
    tx.send(serde_json::json!({"limit": 5})).unwrap();
    c.settings.changed().await.unwrap();
    assert_eq!(c.settings.borrow()["limit"], 5);
}
struct Tick;
#[async_trait]
impl Budget for Tick {
    async fn take(&self, want: u32) -> u32 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        want.min(10_000)
    }
}
struct Count(AtomicU64);
#[async_trait]
impl Workspace for Count {
    async fn write_at(&self, _: usize, _: u64, d: Bytes) -> Result<(), SourceError> {
        self.0.fetch_add(d.len() as u64, Ordering::SeqCst);
        Ok(())
    }
    async fn read_at(&self, _: usize, _: u64, _: u32) -> Result<Bytes, SourceError> {
        unreachable!()
    }
    async fn finished(&self, _: usize) -> Result<(), SourceError> {
        Ok(())
    }
    async fn save_state(&self, _: u32, _: Bytes) -> Result<(), SourceError> {
        Ok(())
    }
}
#[tokio::test(start_paused = true)]
async fn a_managed_source_obeys_limit_and_stop() {
    let p = Proto("torrent", |_| Fit::Exact);
    let ws = Count(AtomicU64::new(0));
    let (tx, rx) = watch::channel(false);
    let (q, lane) = (link("magnet:"), One(NoLane));
    let run = p.run(
        &q,
        &lane,
        Managed {
            ws: &ws,
            budget: &Tick,
            stop: Stop(rx),
            saved: None,
        },
    );
    let (r, _) = tokio::join!(run, async {
        tokio::time::sleep(Duration::from_millis(1050)).await;
        tx.send(true).unwrap();
    });
    r.unwrap();
    assert_eq!(ws.0.load(Ordering::SeqCst), 100_000);
}

// ---- bad cases, added in version 4 after the audits of 2026-12-23 ----
fn exact(id: &'static str) -> Arc<dyn Module> {
    Arc::new(M(
        id,
        &[],
        if id == "a" {
            |_| {
                Ok(Contributions {
                    sources: vec![Arc::new(Proto("a", |_| Fit::Exact))],
                    ..Default::default()
                })
            }
        } else {
            |_| {
                Ok(Contributions {
                    sources: vec![Arc::new(Proto("b", |_| Fit::Exact))],
                    ..Default::default()
                })
            }
        },
    ))
}
#[tokio::test]
async fn two_equal_fits_are_refused_in_any_order() {
    for v in [vec![exact("a"), exact("b")], vec![exact("b"), exact("a")]] {
        let r = Registry::start(v, cx().0).await;
        assert_eq!(
            r.source(&link("https://x")).err(),
            Some(Choice::Ambiguous(vec!["a".into(), "b".into()]))
        );
    }
}
#[tokio::test]
async fn no_fit_is_told() {
    let r = Registry::start(vec![Arc::new(M("http", &[], http))], cx().0).await;
    assert_eq!(r.source(&link("gopher://x")).err(), Some(Choice::Nothing));
}
#[tokio::test]
async fn a_module_may_be_listed_before_the_one_it_needs() {
    let r = Registry::start(
        vec![
            Arc::new(M("child", &["parent"], hls)),
            Arc::new(M("parent", &[], http)),
        ],
        cx().0,
    )
    .await;
    assert!(r.failed.is_empty(), "{:?}", r.failed);
}
#[tokio::test]
async fn an_id_is_used_once() {
    let mut r = Registry::start(
        vec![
            Arc::new(M("http", &[], http)),
            Arc::new(M("http", &[], http)),
        ],
        cx().0,
    )
    .await;
    assert_eq!(r.failed, [("http", "id is taken".to_string())]);
    r.stop("http").await;
    assert_eq!(r.adds().count(), 0);
}
#[tokio::test]
async fn a_circle_of_needs_is_refused_and_the_rest_runs() {
    let r = Registry::start(
        vec![
            Arc::new(M("a", &["b"], http)),
            Arc::new(M("b", &["a"], http)),
            Arc::new(M("http", &[], http)),
        ],
        cx().0,
    )
    .await;
    assert_eq!(r.failed.len(), 2);
    assert_eq!(r.adds().count(), 1);
}
struct Hangs(bool);
#[async_trait]
impl Module for Hangs {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "slow",
            requires: &[],
            capabilities: &[],
            settings_schema: "{}",
        }
    }
    async fn start(&self, _: Context) -> Result<Contributions, ModuleError> {
        Ok(Contributions::default())
    }
    async fn stop(&self) {
        if self.0 {
            panic!("boom")
        }
        std::future::pending::<()>().await
    }
}
#[tokio::test(start_paused = true)]
async fn a_module_that_hangs_or_panics_on_stop_is_dropped() {
    for p in [false, true] {
        let mut r = Registry::start(vec![Arc::new(Hangs(p))], cx().0).await;
        assert_eq!(r.stop("slow").await, ["slow"]);
        assert_eq!(r.adds().count(), 0);
    }
}
#[test]
fn a_request_never_prints_what_is_private() {
    let q = Request {
        link: "https://user:PW@files.example.com/a?token=TOKEN".into(),
        page: Some("https://p/PAGE".into()),
        headers: vec![("cookie".into(), "COOKIE".into())],
        body: Some(Bytes::from_static(b"BODY")),
        credential: Some("site/CRED".into()),
        ..Default::default()
    };
    let s = format!("{q:?}");
    assert!(s.contains("files.example.com"));
    for x in ["PW", "TOKEN", "COOKIE", "BODY", "PAGE", "CRED"] {
        assert!(!s.contains(x), "{x} in {s}");
    }
}
#[test]
fn an_event_survives_the_database() {
    for e in [
        Event::Completed { id: "dl_1".into() },
        Event::Failed {
            id: "dl_1".into(),
            failure: Failure::new("disk.full").with("missing_bytes", 5),
        },
        Event::Module {
            name: "schedule.started".into(),
            version: 1,
            subject: "s1".into(),
            data: serde_json::json!({"a": 1}),
        },
    ] {
        assert_eq!(
            serde_json::from_str::<Event>(&serde_json::to_string(&e).unwrap()).unwrap(),
            e
        );
    }
}
