//! The owner's new ideas, written as modules only. The core is frozen while these are added.
#![cfg(test)]
#[macro_use]
mod common;

use async_trait::async_trait;
use bytes::Bytes;
use common::{Free, NoFiles, NoLane, NoSecrets, One, link};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::{broadcast, watch};
use xd_core::{control::*, lane::*, module::*, source::*, step::*};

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
    unused_commands!();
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
    common::anchor();
    Context {
        events: Events(broadcast::channel(64).0),
        downloads: core.clone(),
        secrets: Arc::new(NoSecrets),
        files: Arc::new(NoFiles),
        settings: watch::channel(json!({})).1,
    }
}
fn new(request: Request) -> New {
    New {
        request,
        ..Default::default()
    }
}
struct Alpha;
#[async_trait]
impl Source for Alpha {
    fn id(&self) -> &str {
        "alpha"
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
struct Zeta {
    zeta: Disk,
}
#[async_trait]
impl Source for Zeta {
    fn id(&self) -> &str {
        "zeta"
    }
    fn fit(&self, r: &Request) -> Fit {
        if r.options.contains_key("zeta") {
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
impl ManagedSource for Zeta {
    async fn run(&self, _: &Request, _: &dyn Lanes, cx: Managed<'_>) -> Result<(), SourceError> {
        let file = self
            .zeta
            .lock()
            .unwrap()
            .clone()
            .ok_or(SourceError::Transient {
                reason: xd_core::source::TransientReason::Interrupted,
                retry_after_secs: None,
            })?;
        cx.budget.take(file.len() as u32).await;
        cx.ws.write_at(0, 0, file).await?;
        *self.zeta.lock().unwrap() = None;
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
#[derive(Default)]
struct Master(Mutex<Vec<u8>>);
#[async_trait]
impl Workspace for Master {
    async fn write_at(&self, _: usize, _: u64, d: Bytes) -> Result<(), SourceError> {
        self.0.lock().unwrap().extend(&d);
        Ok(())
    }
    resting_workspace!();
}

#[tokio::test]
async fn idea1_satellite_fetches_then_master_stores() {
    let core = Arc::new(Core::default());
    let disk: Disk = Arc::new(Mutex::new(Some(Bytes::from_static(b"the file"))));
    let d = disk.clone();
    let r = Registry::start(
        vec![
            Arc::new(M(
                "alpha",
                Box::new(|_| Contributions {
                    sources: vec![Arc::new(Alpha)],
                    ..Default::default()
                }),
            )),
            Arc::new(M(
                "zeta",
                Box::new(move |_| Contributions {
                    sources: vec![Arc::new(Zeta { zeta: d.clone() })],
                    ..Default::default()
                }),
            )),
        ],
        cx(&core),
    )
    .await;
    let mut q = link("https://x/app.exe");
    assert_eq!(r.source(&q).unwrap().id(), "alpha");
    q.options.insert("zeta".into(), json!({"node": "nas"}));
    let s = r.source(&q).unwrap();
    assert_eq!(s.id(), "zeta");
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
struct Eta {
    master_on: Arc<Mutex<bool>>,
    sent: Arc<Mutex<Vec<PathBuf>>>,
}
#[async_trait]
impl Step for Eta {
    fn id(&self) -> &str {
        "eta"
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
    let s = Eta {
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

#[tokio::test]
async fn a_part_ends_when_asked() {
    let core = Arc::new(Core::default());
    let mut running = Registry::start(
        vec![Arc::new(M("alpha", Box::new(|_| Contributions::default())))],
        cx(&core),
    )
    .await;
    assert_eq!(running.stop("alpha").await, ["alpha"]);
}
