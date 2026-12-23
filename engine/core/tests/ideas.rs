//! The owner's new ideas, written as modules only. The core is frozen while these are added.
#![cfg(test)]
use async_trait::async_trait;
use bytes::Bytes;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::{broadcast, watch};
use xd_core::{control::*, lane::*, module::*, source::*, step::*};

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
/// A tiny stand-in for the core's service: asks every gate, then stores the download.
#[derive(Default)]
struct Core {
    rows: Mutex<Vec<Snapshot>>,
    gates: Mutex<Vec<Arc<dyn Gate>>>,
}
#[async_trait]
impl Downloads for Core {
    async fn add(&self, n: New) -> Result<String, ControlError> {
        let gates = self.gates.lock().unwrap().clone();
        let mut state = State::Queued;
        for g in gates {
            match g.check(&n).await {
                Verdict::Allow => {}
                Verdict::Hold(_) => state = State::Held,
                Verdict::Deny { code } => return Err(ControlError::Denied { code }),
            }
        }
        let mut v = self.rows.lock().unwrap();
        let id = format!("dl_{}", v.len());
        v.push(Snapshot {
            id: id.clone(),
            name: n.target.name.clone().unwrap_or_default(),
            target: n.target,
            request: n.request,
            desired: n.desired,
            state,
            hold: None,
            paused_by: None,
            done: 0,
            size: None,
            owner: n.owner,
            by: n.by,
            group: n.group,
            plan: n.plan,
            failure: None,
            added_at: 0,
            revision: 1,
        });
        Ok(id)
    }
    async fn hold(&self, _: &str, _: Failure) -> Result<(), ControlError> {
        unreachable!()
    }
    async fn clear(&self, _: &str, _: &str) -> Result<(), ControlError> {
        unreachable!()
    }
    async fn set(&self, id: &str, d: Desired, _: Option<u64>) -> Result<(), ControlError> {
        self.rows
            .lock()
            .unwrap()
            .iter_mut()
            .find(|s| s.id == id)
            .map(|s| {
                s.state = if d == Desired::Running {
                    State::Running
                } else {
                    State::Paused
                }
            })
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
    async fn get(&self, id: &str) -> Option<Snapshot> {
        self.rows
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.id == id)
            .cloned()
    }
    async fn list(&self, _: Query) -> Page {
        Page {
            items: self.rows.lock().unwrap().clone(),
            next: None,
        }
    }
}
fn cx(core: &Arc<Core>) -> Context {
    Context {
        events: Events(broadcast::channel(64).0),
        downloads: core.clone(),
        secrets: Arc::new(NoSecrets),
        files: Arc::new(NoFiles),
        settings: watch::channel(json!({})).1,
    }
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
fn new(request: Request) -> New {
    New {
        request,
        ..Default::default()
    }
}
fn link(l: &str) -> Request {
    Request {
        link: l.into(),
        ..Default::default()
    }
}

struct Http;
#[async_trait]
impl Source for Http {
    fn id(&self) -> &str {
        "http"
    }
    fn fit(&self, r: &Request) -> Fit {
        if r.link.starts_with("https://") {
            Fit::Generic
        } else {
            Fit::No
        }
    }
    async fn probe(&self, _: &Request, _: &dyn Lane) -> Result<Probe, SourceError> {
        Err(SourceError::Changed)
    }
    fn transfer(&self) -> Transfer<'_> {
        unreachable!()
    }
}
// ---- idea 1: a satellite fetches the whole file and sends it to the master ----
type Disk = Arc<Mutex<Option<Bytes>>>;
struct ViaSatellite {
    satellite: Disk,
}
#[async_trait]
impl Source for ViaSatellite {
    fn id(&self) -> &str {
        "satellite"
    }
    fn fit(&self, r: &Request) -> Fit {
        if r.options.contains_key("satellite") {
            Fit::Exact
        } else {
            Fit::No
        }
    }
    async fn probe(&self, _: &Request, _: &dyn Lane) -> Result<Probe, SourceError> {
        Ok(Probe {
            items: vec![],
            resumable: true,
        })
    }
    fn transfer(&self) -> Transfer<'_> {
        Transfer::Managed(self)
    }
}
#[async_trait]
impl ManagedSource for ViaSatellite {
    async fn run(&self, _: &Request, _: &dyn Lanes, cx: Managed<'_>) -> Result<(), SourceError> {
        let file = self
            .satellite
            .lock()
            .unwrap()
            .clone()
            .ok_or(SourceError::Transient {
                retry_after_secs: None,
            })?;
        cx.budget.take(file.len() as u32).await;
        cx.ws.write_at(0, 0, file).await?;
        *self.satellite.lock().unwrap() = None;
        Ok(())
    }
}
struct M(
    &'static str,
    Box<dyn Fn(&Context) -> Contributions + Send + Sync>,
);
#[async_trait]
impl Module for M {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: self.0,
            requires: &[],
            capabilities: &[],
            settings_schema: "{}",
        }
    }
    async fn start(&self, c: Context) -> Result<Contributions, ModuleError> {
        Ok((self.1)(&c))
    }
}
struct Free;
#[async_trait]
impl Budget for Free {
    async fn take(&self, w: u32) -> u32 {
        w
    }
}
#[derive(Default)]
struct Master(Mutex<Vec<u8>>);
#[async_trait]
impl Workspace for Master {
    async fn write_at(&self, _: usize, _: u64, d: Bytes) -> Result<(), SourceError> {
        self.0.lock().unwrap().extend(&d);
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

#[tokio::test]
async fn idea1_satellite_fetches_then_master_stores() {
    let core = Arc::new(Core::default());
    let disk: Disk = Arc::new(Mutex::new(Some(Bytes::from_static(b"the file"))));
    let d = disk.clone();
    let r = Registry::start(
        vec![
            Arc::new(M(
                "http",
                Box::new(|_| Contributions {
                    sources: vec![Arc::new(Http)],
                    ..Default::default()
                }),
            )),
            Arc::new(M(
                "satellite",
                Box::new(move |_| Contributions {
                    sources: vec![Arc::new(ViaSatellite {
                        satellite: d.clone(),
                    })],
                    ..Default::default()
                }),
            )),
        ],
        cx(&core),
    )
    .await;
    let mut q = link("https://x/app.exe");
    assert_eq!(r.source(&q).unwrap().id(), "http");
    q.options.insert("satellite".into(), json!({"node": "nas"}));
    let s = r.source(&q).unwrap();
    assert_eq!(s.id(), "satellite");
    let (m, (_t, rx)) = (Master::default(), watch::channel(false));
    let Transfer::Managed(t) = s.transfer() else {
        panic!()
    };
    t.run(
        &q,
        &One(NoLane),
        Managed {
            ws: &m,
            budget: &Free,
            stop: Stop(rx),
            saved: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(&*m.0.lock().unwrap(), b"the file");
    assert!(disk.lock().unwrap().is_none());
}
// ---- idea 2: the master is off; the satellite downloads alone and forwards later ----
struct Forward {
    master_on: Arc<Mutex<bool>>,
    sent: Arc<Mutex<Vec<PathBuf>>>,
}
#[async_trait]
impl Step for Forward {
    fn id(&self) -> &str {
        "forward"
    }
    async fn run(
        &self,
        f: Vec<PathBuf>,
        _: &Value,
        _: StepContext<'_>,
    ) -> Result<Vec<PathBuf>, StepError> {
        if !*self.master_on.lock().unwrap() {
            return Err(StepError {
                failure: Failure::new("main.offline"),
                retryable: true,
            });
        }
        self.sent.lock().unwrap().extend(f.clone());
        Ok(f)
    }
}
#[tokio::test]
async fn idea2_forward_waits_for_the_master() {
    let (on, sent) = (Arc::new(Mutex::new(false)), Arc::new(Mutex::new(vec![])));
    let s = Forward {
        master_on: on.clone(),
        sent: sent.clone(),
    };
    let stop = Stop(watch::channel(false).1);
    let core = Core::default();
    let id = core.add(new(link("https://x"))).await.unwrap();
    let snap = core.get(&id).await.unwrap();
    let way = One(NoLane);
    let cx = || StepContext {
        download: &snap,
        secrets: &NoSecrets,
        lanes: &way,
        stop: stop.clone(),
    };
    assert!(
        s.run(vec!["a".into()], &json!({}), cx())
            .await
            .unwrap_err()
            .retryable
    );
    *on.lock().unwrap() = true;
    s.run(vec!["a".into()], &json!({}), cx()).await.unwrap();
    assert_eq!(sent.lock().unwrap().len(), 1);
}
// ---- idea 3: an AI over MCP: a web page becomes a list, the AI picks one, risky files wait for consent ----
struct WebPage;
#[async_trait]
impl Resolver for WebPage {
    fn id(&self) -> &str {
        "page"
    }
    fn fit(&self, _: &Request) -> Fit {
        Fit::Generic
    }
    async fn expand(&self, _: &Request, _: &dyn Lane) -> Result<Vec<Found>, SourceError> {
        let f = |l: &str| Found {
            request: link(l),
            name: l.rsplit('/').next().unwrap().into(),
            size: None,
            kind: FoundKind::File,
        };
        Ok(vec![
            f("https://x/app-1.2-win.exe"),
            f("https://x/app-1.2-mac.dmg"),
        ])
    }
}
struct AiConsent;
#[async_trait]
impl Gate for AiConsent {
    async fn check(&self, n: &New) -> Verdict {
        if n.by.starts_with("mcp:") {
            Verdict::Hold(Failure::new("assist.needs_consent"))
        } else {
            Verdict::Allow
        }
    }
}
struct Mcp {
    downloads: Arc<dyn Downloads>,
    pages: Arc<dyn Resolver>,
}
impl Mcp {
    async fn call(&self, tool: &str, a: Value) -> Value {
        match tool {
            "inspect_page" => json!(
                self.pages
                    .expand(&link(a["url"].as_str().unwrap()), &NoLane)
                    .await
                    .unwrap()
                    .iter()
                    .map(|r| r.request.link.clone())
                    .collect::<Vec<_>>()
            ),
            "add_download" => {
                json!(
                    self.downloads
                        .add(New {
                            by: "mcp:claude".into(),
                            ..new(link(a["url"].as_str().unwrap()))
                        })
                        .await
                        .unwrap()
                )
            }
            "status" => json!(format!(
                "{:?}",
                self.downloads
                    .get(a["id"].as_str().unwrap())
                    .await
                    .unwrap()
                    .state
            )),
            _ => json!(null),
        }
    }
}
#[tokio::test]
async fn idea3_ai_reads_a_site_and_the_owner_confirms() {
    let core = Arc::new(Core::default());
    core.gates.lock().unwrap().push(Arc::new(AiConsent));
    let ai = Mcp {
        downloads: core.clone(),
        pages: Arc::new(WebPage),
    };
    let files = ai.call("inspect_page", json!({"url": "https://x/"})).await;
    assert_eq!(files.as_array().unwrap().len(), 2);
    let id = ai.call("add_download", json!({"url": files[0]})).await;
    assert_eq!(ai.call("status", json!({"id": id})).await, "Held");
    core.set(id.as_str().unwrap(), Desired::Running, None)
        .await
        .unwrap();
    assert_eq!(ai.call("status", json!({"id": id})).await, "Running");
    core.add(new(link("https://x/app-1.2-win.exe")))
        .await
        .unwrap();
    assert_eq!(
        core.list(Query::default()).await.items[1].state,
        State::Queued
    );
}
// ---- idea 4 (mine, unplanned): never download on a metered network ----
struct Metered(bool);
#[async_trait]
impl Gate for Metered {
    async fn check(&self, _: &New) -> Verdict {
        if self.0 {
            Verdict::Hold(Failure::new("network.metered"))
        } else {
            Verdict::Allow
        }
    }
}
#[tokio::test]
async fn idea4_metered_network_holds_everything() {
    let c = Arc::new(Core::default());
    c.gates.lock().unwrap().push(Arc::new(Metered(true)));
    c.add(new(link("https://x"))).await.unwrap();
    assert_eq!(c.list(Query::default()).await.items[0].state, State::Held);
}
// ---- idea 5 (mine, unplanned): a feed adds new files by itself ----
#[tokio::test]
async fn idea5_a_feed_adds_new_items_once() {
    let c = Arc::new(Core::default());
    let feed = |items: Vec<&'static str>| {
        let c = c.clone();
        async move {
            for i in items {
                if !c
                    .list(Query::default())
                    .await
                    .items
                    .iter()
                    .any(|s| s.request.link == i)
                {
                    c.add(new(link(i))).await.unwrap();
                }
            }
        }
    };
    feed(vec!["https://f/1"]).await;
    feed(vec!["https://f/1", "https://f/2"]).await;
    assert_eq!(c.list(Query::default()).await.items.len(), 2);
}
