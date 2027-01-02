//! A running API without the real core: an in-memory `Downloads`, a fake source, a fake lane and a fake disk.
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request as HttpRequest, StatusCode};
use bytes::Bytes;
use http_body_util::BodyExt;
use serde_json::Value;
use tempfile::TempDir;
use tokio::sync::{RwLock, broadcast, watch};
use tower::ServiceExt;
use xd_api_kit::{ApiState, ProgressHub, assemble};
use xd_core::control::{
    ControlError, Desired, Downloads, Events, Failure, LanePolicy, New, Page, Patch, Plan, Query,
    Secret, SecretError, Secrets, Snapshot, State,
};
use xd_core::files::{FileHandle, Files, OnExisting, Place, Removal};
use xd_core::lane::{Endpoint, Lane, LaneError, Stream};
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError, Registry};
use xd_core::source::{
    Fit, Item, Opened, Probe, RangedSource, Request, Source, SourceError, Transfer,
};
use xd_platform_files::DiskFiles;
use xd_platform_os::fake::FakeOs;
use xd_runtime::http::{App, Channels, Desk, routes};
use xd_runtime::store::SqliteDownloads;

/// The link a test uses to say what the fake source does.
pub fn link(path: &str) -> String {
    format!("http://127.0.0.1:17999{path}")
}

/// The first number of `added_at` of the fake core.
pub const START: i64 = 1_700_000_000_000;

#[derive(Default)]
pub struct Fake {
    pub all: Mutex<Vec<Snapshot>>,
    pub removed: Mutex<Vec<(String, Option<Removal>)>>,
    /// The downloads a change made urgent, with the `urgent` value it carried.
    pub urgent: Mutex<Vec<(String, bool)>>,
    pub queries: Mutex<Vec<Query>>,
    pub count: Mutex<u32>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Fake {
    pub fn seed(&self, path: &str, revision: u64) -> String {
        let id = self.next_id();
        let mut snapshot = Snapshot {
            id: id.clone(),
            name: path.trim_start_matches('/').into(),
            target: xd_core::control::Target::default(),
            request: Request {
                link: link(path),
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
            added_at: START,
            revision,
        };
        snapshot.size = Some(1000);
        lock(&self.all).push(snapshot);
        id
    }

    pub fn snapshot(&self, id: &str) -> Snapshot {
        lock(&self.all)
            .iter()
            .find(|s| s.id == id)
            .expect("the download exists")
            .clone()
    }

    pub fn last_query(&self) -> Query {
        lock(&self.queries)
            .last()
            .expect("a list was asked")
            .clone()
    }

    fn next_id(&self) -> String {
        let mut count = lock(&self.count);
        *count += 1;
        format!("dl_{:026}", *count)
    }

    fn with<T>(
        &self,
        id: &str,
        if_revision: Option<u64>,
        change: impl FnOnce(&mut Snapshot) -> Result<T, ControlError>,
    ) -> Result<T, ControlError> {
        let mut all = lock(&self.all);
        let found = all
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or(ControlError::NotFound)?;
        if if_revision.is_some_and(|r| r != found.revision) {
            return Err(ControlError::Conflict {
                current: found.revision,
            });
        }
        change(found)
    }
}

#[async_trait]
impl Downloads for Fake {
    async fn add(&self, new: New) -> Result<String, ControlError> {
        if new.request.link.contains("/denied") {
            return Err(ControlError::Denied {
                code: "quota.exceeded".into(),
            });
        }
        let id = self.seed("/placeholder", 1);
        let mut all = lock(&self.all);
        let slot = all.iter_mut().find(|s| s.id == id).expect("just added");
        slot.name = new.request.link.rsplit('/').next().unwrap_or("").into();
        slot.request = new.request;
        slot.target = new.target;
        slot.owner = new.owner;
        slot.by = new.by;
        slot.group = new.group;
        slot.plan = new.plan;
        slot.desired = new.desired;
        slot.state = if new.desired == Desired::Paused {
            State::Paused
        } else {
            State::Queued
        };
        slot.size = None;
        if slot.request.link.ends_with("/ghost") {
            all.retain(|s| s.id != id);
        }
        Ok(id)
    }

    async fn set(
        &self,
        id: &str,
        desired: Desired,
        if_revision: Option<u64>,
    ) -> Result<(), ControlError> {
        self.with(id, if_revision, |s| {
            if s.request.link.ends_with("/stuck") && desired == Desired::Running {
                return Err(ControlError::NotResumable);
            }
            if s.request.link.ends_with("/vanish") {
                s.id = String::new();
                return Ok(());
            }
            if s.desired != desired {
                s.desired = desired;
                s.state = if desired == Desired::Paused {
                    State::Paused
                } else {
                    State::Queued
                };
                s.revision += 1;
            }
            Ok(())
        })
    }

    async fn hold(&self, _id: &str, _reason: Failure) -> Result<(), ControlError> {
        Ok(())
    }

    async fn clear(&self, _id: &str, _code: &str) -> Result<(), ControlError> {
        Ok(())
    }

    async fn patch(
        &self,
        id: &str,
        patch: Patch,
        if_revision: Option<u64>,
    ) -> Result<(), ControlError> {
        self.with(id, if_revision, |s| {
            if s.request.link.ends_with("/racy") {
                return Err(ControlError::Conflict { current: 99 });
            }
            if let Some(request) = patch.request {
                s.request = request;
            }
            if let Some(plan) = patch.plan {
                s.plan = plan;
            }
            if let Some(group) = patch.group {
                s.group = group;
            }
            if let Some(target) = patch.target {
                s.target = target;
            }
            if let Some(urgent) = patch.urgent {
                lock(&self.urgent).push((id.to_owned(), urgent));
            }
            s.revision += 1;
            Ok(())
        })
    }

    async fn remove(
        &self,
        id: &str,
        files: Option<Removal>,
        if_revision: Option<u64>,
    ) -> Result<(), ControlError> {
        self.with(id, if_revision, |_| Ok(()))?;
        lock(&self.all).retain(|s| s.id != id);
        lock(&self.removed).push((id.to_owned(), files));
        Ok(())
    }

    async fn get(&self, id: &str) -> Option<Snapshot> {
        lock(&self.all).iter().find(|s| s.id == id).cloned()
    }

    async fn list(&self, query: Query) -> Page {
        lock(&self.queries).push(query.clone());
        let all = lock(&self.all);
        let search = query.search.as_deref().map(xd_feature_library::fold);
        let rows: Vec<Snapshot> = all
            .iter()
            .filter(|s| query.states.is_empty() || query.states.contains(&s.state))
            .filter(|s| {
                search.as_ref().is_none_or(|wanted| {
                    xd_feature_library::fold(&format!("{} {}", s.name, s.request.site()))
                        .contains(wanted)
                })
            })
            .cloned()
            .collect();
        let from = match &query.after {
            Some(after) => after.parse::<usize>().unwrap_or(0),
            None => query.skip as usize,
        };
        let limit = if query.limit == 0 {
            100
        } else {
            query.limit as usize
        };
        let end = (from + limit).min(rows.len());
        let items = rows.get(from..end).unwrap_or_default().to_vec();
        let next = (end < rows.len()).then(|| end.to_string());
        Page { items, next }
    }
}

struct NoSecrets;

#[async_trait]
impl Secrets for NoSecrets {
    async fn open(&self, _reference: &str) -> Result<Secret, SecretError> {
        Err(SecretError::Missing)
    }
    async fn put(&self, _name: &str, _secret: Secret) -> Result<String, SecretError> {
        Err(SecretError::Denied)
    }
    async fn remove(&self, _reference: &str) -> Result<(), SecretError> {
        Ok(())
    }
}

/// A disk with two folders: `downloads` has 5000 free bytes, `other` has 1.
pub struct Disk {
    pub broken: bool,
}

#[async_trait]
impl Files for Disk {
    async fn create(&self, _: &Place, _: Option<u64>) -> Result<Box<dyn FileHandle>, Failure> {
        Err(Failure::new("disk.outside"))
    }
    async fn open(&self, _at: &Place) -> Result<Box<dyn FileHandle>, Failure> {
        Err(Failure::new("disk.outside"))
    }
    async fn publish(&self, _: &Place, _: &Place, _: OnExisting) -> Result<Place, Failure> {
        Err(Failure::new("disk.outside"))
    }
    async fn remove(&self, _at: &Place, _how: Removal) -> Result<(), Failure> {
        Err(Failure::new("disk.outside"))
    }
    async fn free(&self, root: &str) -> Result<u64, Failure> {
        match (self.broken, root) {
            (false, "downloads") => Ok(5000),
            (false, "other") => Ok(1),
            _ => Err(Failure::new("disk.outside")),
        }
    }
}

struct Direct;

#[async_trait]
impl Lane for Direct {
    fn id(&self) -> &str {
        "direct"
    }
    async fn lookup(&self, _host: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
        Ok(None)
    }
    async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Refused)
    }
}

/// What the source answers is chosen by the end of the link.
pub struct FakeSource {
    id: &'static str,
    pub lanes: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl Source for FakeSource {
    fn id(&self) -> &str {
        self.id
    }

    fn fit(&self, req: &Request) -> Fit {
        if req.link.starts_with("http") {
            Fit::Generic
        } else {
            Fit::No
        }
    }

    async fn probe(&self, req: &Request, lane: &dyn Lane) -> Result<Probe, SourceError> {
        lock(&self.lanes).push(lane.id().to_owned());
        let item = |name: &str, kind: &str| Item {
            name: name.into(),
            size: Some(1000),
            validator: None,
            modified: None,
            content_type: Some(kind.into()),
            digests: vec![],
            mirrors: vec![],
        };
        let path = req.link.rsplit('/').next().unwrap_or("");
        match path {
            "a.bin" => Ok(Probe {
                items: vec![item("a.bin", "application/octet-stream")],
                resumable: true,
            }),
            "page" => Ok(Probe {
                items: vec![item("page", "text/html; charset=utf-8")],
                resumable: false,
            }),
            "unknown-size" => Ok(Probe {
                items: vec![Item {
                    size: None,
                    content_type: None,
                    ..item("x", "")
                }],
                resumable: false,
            }),
            "empty" => Ok(Probe {
                items: vec![],
                resumable: false,
            }),
            "auth" => Err(SourceError::AuthRequired),
            "changed" => Err(SourceError::Changed),
            "missing" => Err(SourceError::Permanent(
                Failure::new("source.missing").with("status", 404),
            )),
            _ => Err(SourceError::Transient {
                reason: xd_core::source::TransientReason::Interrupted,
                retry_after_secs: None,
            }),
        }
    }

    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(self)
    }
}

#[async_trait]
impl RangedSource for FakeSource {
    async fn open(
        &self,
        _req: &Request,
        _item: &Item,
        _range: Range<u64>,
        _lane: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        Err(SourceError::AuthRequired)
    }
}

struct Closed;

#[async_trait]
impl LanePolicy for Closed {
    async fn allowed(&self, _download: &Snapshot) -> Option<Vec<String>> {
        Some(vec![])
    }
}

/// What the registry of a test holds.
#[derive(Clone, Copy, Default)]
pub struct Parts {
    /// A second source that fits every link equally well.
    pub twin: bool,
    /// A policy that allows no lane.
    pub closed: bool,
    /// No lane at all.
    pub no_lane: bool,
    /// A disk that refuses everything.
    pub broken_disk: bool,
    /// The real disk, in the download folder of the test.
    pub real_disk: bool,
    /// The check of the finished files starts when the list is read.
    pub tidy: bool,
}

struct Parts1 {
    parts: Parts,
    lanes: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl Module for Parts1 {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "fake",
            requires: &[],
            capabilities: &[],
            settings_schema: "{}",
        }
    }

    async fn start(&self, _cx: Context) -> Result<Contributions, ModuleError> {
        let mut adds = Contributions::default();
        adds.sources.push(Arc::new(FakeSource {
            id: "fake.one",
            lanes: self.lanes.clone(),
        }));
        if self.parts.twin {
            adds.sources.push(Arc::new(FakeSource {
                id: "fake.two",
                lanes: self.lanes.clone(),
            }));
        }
        if !self.parts.no_lane {
            adds.lanes.push(Arc::new(Direct));
        }
        if self.parts.closed {
            adds.lane_policies.push(Arc::new(Closed));
        }
        Ok(adds)
    }
}

/// The API on a router, with everything a test looks at.
pub struct Rig {
    pub router: Router,
    pub fake: Arc<Fake>,
    pub app: Arc<App>,
    pub lanes: Arc<Mutex<Vec<String>>>,
    pub folder: std::path::PathBuf,
    /// The modules that run; a test adds and stops modules here.
    pub registry: Arc<RwLock<Registry>>,
    /// What the modules are lent.
    pub cx: Context,
    pub state: ApiState,
    /// The home folder: `engine.db` is in it.
    pub home: std::path::PathBuf,
    pub store: Arc<SqliteDownloads>,
    pub hub: Arc<ProgressHub>,
    pub os: Arc<FakeOs>,
    pub _dir: TempDir,
}

/// The three downloads that one pattern added, and the group they share.
pub fn one_new_group(rig: &Rig) -> String {
    let all = rig.fake.all.lock().expect("the downloads");
    assert_eq!(all.len(), 3);
    let group = all[0].group.clone().expect("a group");
    assert!(group.starts_with("grp_"), "{group}");
    assert!(
        all.iter()
            .all(|item| item.group.as_deref() == Some(group.as_str()))
    );
    group
}

/// The check of the finished files over the download folder `downloads`; the days are never.
pub fn tidy_over(
    pool: &xd_store_kit::Pool,
    folder: &std::path::Path,
) -> Arc<xd_feature_library::Tidy> {
    let roots = BTreeMap::from([("downloads".to_owned(), folder.to_path_buf())]);
    let (_keep, settings) = watch::channel(serde_json::json!({}));
    Arc::new(xd_feature_library::Tidy::new(
        pool.clone(),
        Arc::new(DiskFiles::new(roots)),
        settings,
    ))
}

pub async fn rig() -> Rig {
    rig_with(Parts::default()).await
}

pub async fn rig_with(parts: Parts) -> Rig {
    rig_with_channels(parts, Channels::default()).await
}

pub async fn rig_with_channels(parts: Parts, channels: Channels) -> Rig {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("engine.db"))
        .await
        .expect("open");
    let store = Arc::new(SqliteDownloads::open(pool.clone()).await.expect("tables"));
    let folder = dir.path().join("Downloads");
    std::fs::create_dir_all(&folder).expect("download folder");
    let fake = Arc::new(Fake::default());
    let events = Events(broadcast::channel(4).0);
    let files: Arc<dyn Files> = if parts.real_disk {
        let roots = BTreeMap::from([("downloads".to_owned(), folder.clone())]);
        Arc::new(DiskFiles::new(roots))
    } else {
        Arc::new(Disk {
            broken: parts.broken_disk,
        })
    };
    let (_tx, settings) = watch::channel(Value::Null);
    let cx = Context {
        events: events.clone(),
        downloads: fake.clone(),
        secrets: Arc::new(NoSecrets),
        files: files.clone(),
        settings,
    };
    let lanes = Arc::new(Mutex::new(Vec::new()));
    let module = Parts1 {
        parts,
        lanes: lanes.clone(),
    };
    let registry = Registry::start(vec![Arc::new(module)], cx.clone()).await;
    let registry = Arc::new(RwLock::new(registry));
    let (hub, os) = (Arc::new(ProgressHub::new()), Arc::new(FakeOs::default()));
    let desk = Desk {
        store: store.clone(),
        hub: hub.clone(),
        os: os.clone(),
    };
    let app = App::new(registry.clone(), files, &folder, desk);
    let app = if parts.tidy {
        xd_feature_library::prepare(&pool).await.expect("library");
        app.with_tidy(tidy_over(&pool, &folder))
    } else {
        app
    };
    let app = Arc::new(app.with_channels(channels));
    let state = ApiState {
        downloads: fake.clone(),
        pool,
        events,
    };
    let (router, _) = assemble(
        vec![
            routes(app.clone()),
            xd_feature_library::saved_filter_routes(),
        ],
        state.clone(),
    );
    Rig {
        router,
        fake,
        app,
        lanes,
        folder,
        registry,
        cx,
        state,
        home: dir.path().to_path_buf(),
        store,
        hub,
        os,
        _dir: dir,
    }
}

/// What an answer holds.
pub struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Value,
}

impl Answer {
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }

    /// The answer must be a problem with this status and code.
    pub fn problem(&self, status: u16, code: &str) -> &Value {
        assert_eq!(self.status.as_u16(), status, "{}", self.body);
        assert_eq!(self.body["code"], code, "{}", self.body);
        assert_eq!(self.body["status"], status);
        assert_eq!(self.body["type"], "about:blank");
        assert!(
            self.body["request_id"]
                .as_str()
                .is_some_and(|r| !r.is_empty())
        );
        assert_eq!(self.header("content-type"), "application/problem+json");
        &self.body["values"]
    }
}

/// A request with these headers, exactly as given.
pub fn request(
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Bytes>,
) -> HttpRequest<Body> {
    let mut builder = HttpRequest::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder
        .body(body.map_or_else(Body::empty, Body::from))
        .expect("a request")
}

/// What the router answers to the request.
pub async fn answer(router: &Router, request: HttpRequest<Body>) -> Answer {
    let response = router.clone().oneshot(request).await.expect("an answer");
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.expect("a body").to_bytes();
    Answer {
        status: parts.status,
        headers: parts.headers,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

impl Rig {
    pub async fn call(
        &self,
        method: Method,
        uri: &str,
        headers: &[(&str, &str)],
        body: Option<Bytes>,
    ) -> Answer {
        answer(&self.router, request(method, uri, headers, body)).await
    }

    pub async fn get(&self, uri: &str) -> Answer {
        self.call(Method::GET, uri, &[], None).await
    }

    pub async fn send(
        &self,
        method: Method,
        uri: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> Answer {
        let mut all = vec![("content-type", "application/json")];
        all.extend_from_slice(headers);
        self.call(method, uri, &all, Some(Bytes::from(body.to_string())))
            .await
    }

    pub async fn post(&self, uri: &str, body: &Value) -> Answer {
        self.send(Method::POST, uri, &[], body).await
    }

    pub async fn patch(&self, id: &str, if_match: Option<&str>, body: &Value) -> Answer {
        let uri = format!("/api/v1/downloads/{id}");
        match if_match {
            Some(tag) => {
                self.send(Method::PATCH, &uri, &[("if-match", tag)], body)
                    .await
            }
            None => self.send(Method::PATCH, &uri, &[], body).await,
        }
    }

    pub async fn delete(&self, uri: &str, if_match: Option<&str>) -> Answer {
        match if_match {
            Some(tag) => {
                self.call(Method::DELETE, uri, &[("if-match", tag)], None)
                    .await
            }
            None => self.call(Method::DELETE, uri, &[], None).await,
        }
    }
}

/// Header values of a request as the API receives them.
pub fn headers_of(request: &Request) -> BTreeMap<String, String> {
    request.headers.iter().cloned().collect()
}

/// An answer with its body as bytes, for the routes that do not answer JSON.
pub struct Raw {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Result<Bytes, axum::Error>,
}

impl Raw {
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }

    pub fn bytes(&self) -> &[u8] {
        self.body.as_ref().expect("a whole body")
    }

    /// The body as the problem it holds.
    pub fn problem(&self, status: u16, code: &str) {
        assert_eq!(self.status.as_u16(), status);
        let body: Value = serde_json::from_slice(self.bytes()).expect("a problem");
        assert_eq!(body["code"], code, "{body}");
        assert_eq!(self.header("content-type"), "application/problem+json");
    }
}

/// What the router answers, with the body kept as it is.
pub async fn answer_raw(router: &Router, request: HttpRequest<Body>) -> Raw {
    let response = router.clone().oneshot(request).await.expect("an answer");
    let (parts, body) = response.into_parts();
    Raw {
        status: parts.status,
        headers: parts.headers,
        body: body.collect().await.map(|collected| collected.to_bytes()),
    }
}

/// A download in this state, owned by the user of the engine.
pub fn snapshot(number: u32, state: State) -> Snapshot {
    Snapshot {
        id: format!("dl_{number:026}"),
        name: format!("file{number}.bin"),
        target: xd_core::control::Target {
            root: "downloads".into(),
            ..xd_core::control::Target::default()
        },
        request: Request {
            link: link("/a.bin"),
            ..Request::default()
        },
        desired: Desired::Running,
        state,
        hold: None,
        paused_by: None,
        done: 0,
        size: Some(1000),
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Plan::default(),
        failure: None,
        added_at: START + i64::from(number),
        revision: 1,
    }
}
