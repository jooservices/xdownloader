//! One behaviour for each of the nine gaps of contract v2, named after the approved feature that needs it.
#![cfg(test)]
use async_trait::async_trait;
use bytes::Bytes;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::sync::{broadcast, watch};
use xd_core::{control::*, lane::*, module::*, source::*};

#[derive(Default)]
struct Core(Mutex<BTreeMap<String, Snapshot>>);
impl Core {
    fn edit(
        &self,
        id: &str,
        rev: Option<u64>,
        f: impl FnOnce(&mut Snapshot),
    ) -> Result<(), ControlError> {
        let mut m = self.0.lock().unwrap();
        let s = m.get_mut(id).ok_or(ControlError::NotFound)?;
        if rev.is_some_and(|r| r != s.revision) {
            return Err(ControlError::Conflict {
                current: s.revision,
            });
        }
        f(s);
        s.revision += 1;
        Ok(())
    }
}
#[async_trait]
impl Downloads for Core {
    async fn add(&self, n: New) -> Result<String, ControlError> {
        let mut m = self.0.lock().unwrap();
        let id = format!("dl_{}", m.len());
        m.insert(
            id.clone(),
            Snapshot {
                id: id.clone(),
                name: n.target.name.clone().unwrap_or_default(),
                target: n.target,
                request: n.request,
                desired: n.desired,
                state: State::Queued,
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
            },
        );
        Ok(id)
    }
    async fn hold(&self, _: &str, _: Failure) -> Result<(), ControlError> {
        unreachable!()
    }
    async fn clear(&self, _: &str, _: &str) -> Result<(), ControlError> {
        unreachable!()
    }
    async fn set(&self, id: &str, d: Desired, v: Option<u64>) -> Result<(), ControlError> {
        self.edit(id, v, |s| {
            s.state = if d == Desired::Paused {
                State::Paused
            } else {
                State::Running
            }
        })
    }
    async fn patch(&self, id: &str, p: Patch, v: Option<u64>) -> Result<(), ControlError> {
        self.edit(id, v, |s| {
            if let Some(r) = p.request {
                s.request = r;
            }
            if let Some(x) = p.plan {
                s.plan = x;
            }
            if let Some(g) = p.group {
                s.group = g
            }
        })
    }
    async fn remove(
        &self,
        id: &str,
        _: Option<xd_core::files::Removal>,
        _: Option<u64>,
    ) -> Result<(), ControlError> {
        self.0
            .lock()
            .unwrap()
            .remove(id)
            .map(|_| ())
            .ok_or(ControlError::NotFound)
    }
    async fn get(&self, id: &str) -> Option<Snapshot> {
        self.0.lock().unwrap().get(id).cloned()
    }
    async fn list(&self, _: Query) -> Page {
        Page {
            items: self.0.lock().unwrap().values().cloned().collect(),
            next: None,
        }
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
struct Vault;
#[async_trait]
impl Secrets for Vault {
    async fn open(&self, r: &str) -> Result<Secret, SecretError> {
        (r == "site/lms")
            .then(|| Secret("hunter2".into()))
            .ok_or(SecretError::Missing)
    }
    async fn put(&self, n: &str, _: Secret) -> Result<String, SecretError> {
        Ok(n.into())
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Ok(())
    }
}
fn cx() -> Context {
    Context {
        events: Events(broadcast::channel(8).0),
        downloads: Arc::new(Core::default()),
        secrets: Arc::new(Vault),
        files: Arc::new(NoFiles),
        settings: watch::channel(serde_json::json!({})).1,
    }
}
fn new(l: &str) -> New {
    New {
        request: Request {
            link: l.into(),
            ..Default::default()
        },
        owner: "an".into(),
        by: "mcp:claude".into(),
        group: Some("photos".into()),
        ..Default::default()
    }
}

#[tokio::test]
async fn f227_remove() {
    let d = cx().downloads;
    let id = d.add(new("https://x")).await.unwrap();
    d.remove(&id, None, None).await.unwrap();
    assert!(d.get(&id).await.is_none());
    assert_eq!(d.remove(&id, None, None).await, Err(ControlError::NotFound));
}
#[tokio::test]
async fn f4_131_155_223_change_a_download_and_refuse_a_stale_change() {
    let d = cx().downloads;
    let id = d.add(new("https://old")).await.unwrap();
    let plan = Plan {
        connections: Some(4),
        bytes_per_sec: Some(5_000_000),
        priority: 1,
        queue: None,
    };
    d.patch(
        &id,
        Patch {
            plan: Some(plan.clone()),
            request: Some(Request {
                link: "https://new".into(),
                ..Default::default()
            }),
            ..Default::default()
        },
        Some(1),
    )
    .await
    .unwrap();
    let s = d.get(&id).await.unwrap();
    assert_eq!(
        (s.plan, s.request.link.as_str(), s.revision),
        (plan, "https://new", 2)
    );
    assert_eq!(
        d.patch(&id, Patch::default(), Some(1)).await,
        Err(ControlError::Conflict { current: 2 })
    );
}
#[tokio::test]
async fn f324_325_122_owner_actor_and_bundle_are_kept() {
    let d = cx().downloads;
    let id = d.add(new("https://x")).await.unwrap();
    let s = d.get(&id).await.unwrap();
    assert_eq!(
        (s.owner.as_str(), s.by.as_str(), s.group.as_deref()),
        ("an", "mcp:claude", Some("photos"))
    );
}

#[derive(Default)]
struct Disk {
    data: Mutex<Vec<u8>>,
    whole: Mutex<bool>,
}
#[async_trait]
impl Workspace for Disk {
    async fn write_at(&self, _: usize, o: u64, d: Bytes) -> Result<(), SourceError> {
        let mut v = self.data.lock().unwrap();
        let e = o as usize + d.len();
        if v.len() < e {
            v.resize(e, 0);
        }
        v[o as usize..e].copy_from_slice(&d);
        Ok(())
    }
    async fn read_at(&self, _: usize, o: u64, l: u32) -> Result<Bytes, SourceError> {
        Ok(Bytes::copy_from_slice(
            &self.data.lock().unwrap()[o as usize..o as usize + l as usize],
        ))
    }
    async fn finished(&self, _: usize) -> Result<(), SourceError> {
        *self.whole.lock().unwrap() = true;
        Ok(())
    }
    async fn save_state(&self, _: u32, _: Bytes) -> Result<(), SourceError> {
        Ok(())
    }
}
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
struct Free;
#[async_trait]
impl Budget for Free {
    async fn take(&self, w: u32) -> u32 {
        w
    }
}
#[derive(Clone)]
struct Wan(&'static str);
#[async_trait]
impl Lane for Wan {
    fn id(&self) -> &str {
        self.0
    }
    async fn lookup(&self, _: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
        Err(LaneError::Refused)
    }
    async fn connect(&self, _: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Refused)
    }
}
/// The first copy of the piece is damaged; it is found by reading back, then fetched again. After that it shares until told to stop.
struct Torrent;
#[async_trait]
impl ManagedSource for Torrent {
    async fn run(
        &self,
        _: &Request,
        _: &dyn Lanes,
        mut cx: Managed<'_>,
    ) -> Result<(), SourceError> {
        for piece in [&b"bad!"[..], b"good"] {
            cx.ws.write_at(0, 0, Bytes::copy_from_slice(piece)).await?;
            if cx.ws.read_at(0, 0, 4).await? == b"good"[..] {
                break;
            }
        }
        cx.ws.finished(0).await?;
        cx.stop.wait().await;
        Ok(())
    }
}
#[tokio::test]
async fn f28_30_a_torrent_checks_its_pieces_and_is_done_while_it_still_shares() {
    let (ws, (tx, rx)) = (Disk::default(), watch::channel(false));
    let (q, lane) = (Request::default(), One(Wan("a")));
    let run = Torrent.run(
        &q,
        &lane,
        Managed {
            ws: &ws,
            budget: &Free,
            stop: Stop(rx),
            saved: None,
        },
    );
    let (r, ()) = tokio::join!(run, async {
        tokio::task::yield_now().await;
        assert_eq!(&*ws.data.lock().unwrap(), b"good");
        assert!(*ws.whole.lock().unwrap());
        tx.send(true).unwrap();
    });
    r.unwrap();
}
#[tokio::test]
async fn f257_276_a_module_opens_a_password_and_debug_never_prints_it() {
    let s = cx().secrets.open("site/lms").await.unwrap();
    assert_eq!(s.0, "hunter2");
    assert_eq!(format!("{s:?}"), "Secret(***)");
    assert!(cx().secrets.open("other").await.is_err());
}

struct M(&'static str, &'static [&'static str], fn() -> Contributions);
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
    async fn start(&self, _: Context) -> Result<Contributions, ModuleError> {
        Ok((self.2)())
    }
}
struct Only(&'static str, &'static [&'static str]);
#[async_trait]
impl LanePolicy for Only {
    async fn allowed(&self, d: &Snapshot) -> Option<Vec<String>> {
        d.request
            .link
            .contains(self.0)
            .then(|| self.1.iter().map(|s| s.to_string()).collect())
    }
}
#[tokio::test]
async fn f167_168_170_policies_narrow_the_lanes_and_vpn_only_never_leaks() {
    let c = cx();
    let mut r = Registry::start(
        vec![
            Arc::new(M("wan", &[], || Contributions {
                lanes: vec![Arc::new(Wan("main")), Arc::new(Wan("second"))],
                ..Default::default()
            })),
            Arc::new(M("vpn", &[], || Contributions {
                lanes: vec![Arc::new(Wan("vpn"))],
                ..Default::default()
            })),
            Arc::new(M("rules", &[], || Contributions {
                lane_policies: vec![Arc::new(Only("congty.vn", &["vpn"]))],
                ..Default::default()
            })),
        ],
        c.clone(),
    )
    .await;
    let ids = async |r: &Registry, l: &str| {
        let id = c.downloads.add(new(l)).await.unwrap();
        let s = c.downloads.get(&id).await.unwrap();
        r.lanes(&s)
            .await
            .iter()
            .map(|l| l.id().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&r, "https://x").await, ["main", "second", "vpn"]);
    assert_eq!(ids(&r, "https://a.congty.vn").await, ["vpn"]);
    r.stop("vpn").await;
    assert!(ids(&r, "https://a.congty.vn").await.is_empty());
}
#[tokio::test]
async fn e13_f311_a_module_goes_off_with_what_needs_it_and_comes_back() {
    let m = |id, needs| -> Arc<dyn Module> {
        Arc::new(M(id, needs, || Contributions {
            lanes: vec![Arc::new(Wan("l"))],
            ..Default::default()
        }))
    };
    let mut r = Registry::start(
        vec![m("http", &[]), m("video", &["http"]), m("ftp", &[])],
        cx(),
    )
    .await;
    assert_eq!(r.stop("http").await, ["video", "http"]);
    assert_eq!(r.adds().count(), 1);
    r.add(m("http", &[]), cx()).await;
    assert_eq!(r.adds().count(), 2);
}
#[test]
fn f294_a_failure_carries_values_not_a_sentence() {
    let f = Failure {
        code: "disk.full".into(),
        values: [("missing_bytes".to_string(), "71300000000".to_string())].into(),
    };
    assert!(matches!(SourceError::Permanent(f.clone()), SourceError::Permanent(g) if g == f));
}
#[test]
fn the_safe_defaults() {
    assert_eq!(
        xd_core::source::Request::default().purpose,
        xd_core::source::Purpose::User
    );
    let q = xd_core::control::Query::default();
    assert!(q.sort.down && q.sort.by == xd_core::control::SortBy::Added && q.filter.is_empty());
}

struct Videos;
#[async_trait]
impl xd_core::module::Placer for Videos {
    async fn place(&self, _: &New, item: &Item) -> Option<xd_core::control::Target> {
        item.name
            .ends_with(".mp4")
            .then(|| xd_core::control::Target {
                folder: "Video".into(),
                ..Default::default()
            })
    }
}
#[tokio::test]
async fn a_module_chooses_the_folder() {
    let r = Registry::start(
        vec![Arc::new(M("library", &[], || Contributions {
            placers: vec![Arc::new(Videos)],
            ..Default::default()
        }))],
        cx(),
    )
    .await;
    let item = |name: &str| Item {
        name: name.into(),
        size: None,
        validator: None,
        modified: None,
        content_type: None,
        digests: vec![],
        mirrors: vec![],
    };
    assert_eq!(
        r.place(&New::default(), &item("a.mp4"))
            .await
            .map(|t| t.folder),
        Some("Video".into())
    );
    assert!(r.place(&New::default(), &item("a.zip")).await.is_none());
}
