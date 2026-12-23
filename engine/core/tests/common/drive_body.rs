// Included by the library harness and by every integration test.
// Each compilation of the core owns a copy of these functions; this body runs every branch of that copy.

use async_trait::async_trait;
use std::sync::Arc;
use xd_core::control::{
    ControlError, Desired, Downloads, Events, Failure, LanePolicy, New, Page, Patch, Plan, Query,
    Secret, Secrets, Snapshot, Sort, State, Stop, Target,
};
use xd_core::files::{FileHandle, Files, OnExisting, Place, Removal};
use xd_core::lane::{Endpoint, Lane, LaneError, Lanes, Stream};
use xd_core::module::{
    Choice, Context, Contributions, Manifest, Module, ModuleError, Placer, Registry,
};
use xd_core::source::{
    Fit, Item, Opened, Probe, RangedSource, Request, Source, SourceError, Transfer,
};
use xd_core::step::{Step, StepContext, StepError};

struct Set;
#[async_trait]
impl Lanes for Set {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        vec![Arc::new(Way("a"))]
    }
    async fn changed(&self) {}
}

fn rank(id: &str, link: &str) -> Fit {
    if link == "zzz" {
        return Fit::No;
    }
    if id == "wide" {
        return Fit::Generic;
    }
    if id == "one" && link == "solo" {
        return Fit::Exact;
    }
    if (id == "left" || id == "right") && link == "pair" {
        return Fit::Exact;
    }
    Fit::No
}

struct Feed(&'static str);
#[async_trait]
impl Source for Feed {
    fn id(&self) -> &str {
        self.0
    }
    fn fit(&self, req: &Request) -> Fit {
        rank(self.0, &req.link)
    }
    async fn probe(&self, _: &Request, _: &dyn Lane) -> Result<Probe, SourceError> {
        Err(SourceError::Changed)
    }
    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(self)
    }
}
#[async_trait]
impl RangedSource for Feed {
    async fn open(
        &self,
        _: &Request,
        _: &Item,
        _: std::ops::Range<u64>,
        _: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        Err(SourceError::Changed)
    }
}

#[derive(Clone)]
struct Way(&'static str);
#[async_trait]
impl Lane for Way {
    fn id(&self) -> &str {
        self.0
    }
    async fn lookup(&self, _: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
        Ok(None)
    }
    async fn connect(&self, _: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Unreachable)
    }
}

struct Rule;
#[async_trait]
impl LanePolicy for Rule {
    async fn allowed(&self, download: &Snapshot) -> Option<Vec<String>> {
        if download.by == "only" {
            Some(vec!["a".into()])
        } else {
            None
        }
    }
}

struct Shelf;
#[async_trait]
impl Placer for Shelf {
    async fn place(&self, _: &New, item: &Item) -> Option<Target> {
        if item.name == "keep" {
            Some(Target {
                folder: "box".into(),
                ..Default::default()
            })
        } else {
            None
        }
    }
}

struct After;
#[async_trait]
impl Step for After {
    fn id(&self) -> &str {
        "after"
    }
    async fn run(
        &self,
        files: Vec<std::path::PathBuf>,
        _: &serde_json::Value,
        _: StepContext<'_>,
    ) -> Result<Vec<std::path::PathBuf>, StepError> {
        Ok(files)
    }
}

struct Quiet;
#[async_trait]
impl Downloads for Quiet {
    async fn add(&self, _: New) -> Result<String, ControlError> {
        Ok("dl_0".into())
    }
    async fn set(&self, _: &str, _: Desired, _: Option<u64>) -> Result<(), ControlError> {
        Ok(())
    }
    async fn hold(&self, _: &str, _: Failure) -> Result<(), ControlError> {
        Ok(())
    }
    async fn clear(&self, _: &str, _: &str) -> Result<(), ControlError> {
        Ok(())
    }
    async fn patch(&self, _: &str, _: Patch, _: Option<u64>) -> Result<(), ControlError> {
        Ok(())
    }
    async fn remove(&self, _: &str, _: Option<Removal>, _: Option<u64>) -> Result<(), ControlError> {
        Ok(())
    }
    async fn get(&self, _: &str) -> Option<Snapshot> {
        None
    }
    async fn list(&self, _: Query) -> Page {
        Page::default()
    }
}

struct Blank;
#[async_trait]
impl Files for Blank {
    async fn create(&self, _: &Place, _: Option<u64>) -> Result<Box<dyn FileHandle>, Failure> {
        Err(Failure::new("skip"))
    }
    async fn open(&self, _: &Place) -> Result<Box<dyn FileHandle>, Failure> {
        Err(Failure::new("skip"))
    }
    async fn publish(&self, _: &Place, _: &Place, _: OnExisting) -> Result<Place, Failure> {
        Err(Failure::new("skip"))
    }
    async fn remove(&self, _: &Place, _: Removal) -> Result<(), Failure> {
        Err(Failure::new("skip"))
    }
    async fn free(&self, _: &str) -> Result<u64, Failure> {
        Ok(1)
    }
}
#[async_trait]
impl xd_core::control::Secrets for Blank {
    async fn open(&self, _: &str) -> Result<Secret, xd_core::control::SecretError> {
        Err(xd_core::control::SecretError::Missing)
    }
    async fn put(&self, name: &str, _: Secret) -> Result<String, xd_core::control::SecretError> {
        Ok(name.into())
    }
    async fn remove(&self, _: &str) -> Result<(), xd_core::control::SecretError> {
        Ok(())
    }
}

struct Piece {
    id: &'static str,
    needs: &'static [&'static str],
    kind: u8,
    adds: fn() -> Contributions,
}
#[async_trait]
impl Module for Piece {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: self.id,
            requires: self.needs,
            capabilities: &[],
            settings_schema: "{}",
        }
    }
    async fn start(&self, _: Context) -> Result<Contributions, ModuleError> {
        if self.kind == 1 {
            return Err(ModuleError("no".into()));
        }
        if self.kind == 2 {
            panic!("boom");
        }
        Ok((self.adds)())
    }
}

fn plain() -> Contributions {
    Contributions::default()
}
fn bundle() -> Contributions {
    let feed = |id| Arc::new(Feed(id)) as Arc<dyn Source>;
    Contributions {
        sources: vec![
            feed("none"),
            feed("wide"),
            feed("one"),
            feed("left"),
            feed("right"),
        ],
        lanes: vec![Arc::new(Way("a")), Arc::new(Way("b"))],
        lane_policies: vec![Arc::new(Rule)],
        placers: vec![Arc::new(Shelf)],
        steps: vec![Arc::new(After)],
        ..Default::default()
    }
}
fn part(
    id: &'static str,
    needs: &'static [&'static str],
    kind: u8,
    adds: fn() -> Contributions,
) -> Arc<dyn Module> {
    Arc::new(Piece {
        id,
        needs,
        kind,
        adds,
    })
}
fn context() -> Context {
    let (_tx, rx) = tokio::sync::watch::channel(serde_json::json!({}));
    Context {
        events: Events(tokio::sync::broadcast::channel(8).0),
        downloads: Arc::new(Quiet),
        secrets: Arc::new(Blank),
        files: Arc::new(Blank),
        settings: rx,
    }
}
fn ask(link: &str) -> Request {
    Request {
        link: link.into(),
        ..Default::default()
    }
}
fn item(name: &str) -> Item {
    Item {
        name: name.into(),
        size: None,
        validator: None,
        modified: None,
        content_type: None,
        digests: Vec::new(),
        mirrors: Vec::new(),
    }
}
fn snap(by: &str) -> Snapshot {
    Snapshot {
        id: "dl_0".into(),
        name: "n".into(),
        target: Target::default(),
        request: Request::default(),
        desired: Desired::Running,
        state: State::Queued,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: "local".into(),
        by: by.into(),
        group: None,
        plan: Plan::default(),
        failure: None,
        added_at: 0,
        revision: 1,
    }
}
fn names_of(lanes: Vec<&Arc<dyn Lane>>) -> Vec<String> {
    lanes.iter().map(|lane| lane.id().to_owned()).collect()
}
fn schema(step: &dyn Step) -> &'static str {
    step.options_schema()
}
fn sockets(lane: &dyn Lane) -> Option<xd_core::lane::Binding> {
    lane.binding()
}
fn host(link: &str) -> String {
    ask(link).site().to_owned()
}

async fn touch_feed(feed: &Feed, way: &Way) {
    let req = ask("zzz");
    let _ = feed.probe(&req, way).await;
    let _kept = feed.transfer();
    let _ = RangedSource::open(feed, &req, &item("n"), 0..1, way).await;
    let _ = way.lookup("files.example").await;
    let _ = way
        .connect(&Endpoint {
            host: "files.example".into(),
            port: 9,
        })
        .await;
}
async fn touch_commands(quiet: &Quiet) {
    let _ = quiet.add(New::default()).await;
    let _ = quiet.set("dl_0", Desired::Paused, Some(1)).await;
    let _ = quiet.hold("dl_0", Failure::new("disk.full")).await;
    let _ = quiet.clear("dl_0", "disk.full").await;
    let _ = quiet.patch("dl_0", Patch::default(), None).await;
    let _ = quiet.remove("dl_0", Some(Removal::Delete), None).await;
    let _ = quiet.get("dl_0").await;
    let _ = quiet.list(Query::default()).await;
}
async fn touch_disk(blank: &Blank) {
    let place = Place {
        root: "main".into(),
        path: "a".into(),
    };
    let _ = Files::create(blank, &place, Some(1)).await;
    let _ = Files::open(blank, &place).await;
    let _ = Files::publish(blank, &place, &place, OnExisting::Rename).await;
    let _ = Files::remove(blank, &place, Removal::Trash).await;
    let _ = blank.free("main").await;
    let _ = Secrets::open(blank, "ref").await;
    let _ = Secrets::put(blank, "ref", Secret("s".into())).await;
    let _ = Secrets::remove(blank, "ref").await;
}
async fn touch_after(blank: &Blank) {
    let set = Set;
    let _lanes = set.allowed();
    set.changed().await;
    let download = snap("else");
    let (_tx, rx) = tokio::sync::watch::channel(true);
    let _ = After
        .run(
            Vec::new(),
            &serde_json::Value::Null,
            StepContext {
                download: &download,
                secrets: blank,
                lanes: &set,
                stop: Stop(rx),
            },
        )
        .await;
    assert_eq!(After.id(), "after");
    Piece {
        id: "z",
        needs: &[],
        kind: 0,
        adds: plain,
    }
    .stop()
    .await;
}
async fn exercise_fakes() {
    let feed = Feed("none");
    let way = Way("a");
    touch_feed(&feed, &way).await;
    touch_commands(&Quiet).await;
    let blank = Blank;
    touch_disk(&blank).await;
    touch_after(&blank).await;
}

async fn both_sides_of_an_end() {
    let (tx, rx) = tokio::sync::watch::channel(false);
    let mut waiting = Stop(rx);
    let job = tokio::spawn(async move {
        waiting.wait().await;
    });
    tx.send(true).unwrap();
    job.await.unwrap();
    let (gone, rx) = tokio::sync::watch::channel(false);
    drop(gone);
    let mut done = Stop(rx);
    done.wait().await;
}

#[tokio::test]
async fn a_running_set_uses_every_branch() {
    let mut running = Registry::start(
        vec![
            part("hub", &[], 0, bundle),
            part("hub", &[], 0, plain),
            part("child", &["hub"], 0, plain),
            part("lost", &["ghost"], 0, plain),
            part("bad", &[], 1, plain),
            part("boom", &[], 2, plain),
            part("left", &["right"], 0, plain),
            part("right", &["left"], 0, plain),
        ],
        context(),
    )
    .await;
    assert!(running.failed.iter().any(|f| f.0 == "hub" && f.1 == "id is taken"));
    assert!(running.failed.iter().any(|f| f.0 == "lost" && f.1 == "needs ghost"));
    assert!(running.failed.iter().any(|f| f.0 == "bad" && f.1 == "no"));
    assert!(running.failed.iter().any(|f| f.0 == "boom" && f.1.starts_with("crashed:")));
    assert!(running.failed.iter().any(|f| f.0 == "left" && f.1 == "needs right"));
    assert!(running.failed.iter().any(|f| f.0 == "right" && f.1 == "needs left"));
    assert_eq!(running.adds().count(), 2);
    assert_eq!(running.source(&ask("zzz")).err(), Some(Choice::Nothing));
    assert_eq!(running.source(&ask("solo")).unwrap().id(), "one");
    assert_eq!(
        running.source(&ask("pair")).err(),
        Some(Choice::Ambiguous(vec!["left".into(), "right".into()]))
    );
    assert!(running.place(&New::default(), &item("other")).await.is_none());
    assert_eq!(
        running.place(&New::default(), &item("keep")).await.unwrap().folder,
        "box"
    );
    assert_eq!(names_of(running.lanes(&snap("only")).await), vec!["a".to_string()]);
    assert_eq!(
        names_of(running.lanes(&snap("else")).await),
        vec!["a".to_string(), "b".to_string()]
    );
    assert_eq!(schema(&After), "{}");
    assert!(sockets(&Way("a")).is_none());
    running.add(part("bad", &[], 0, plain), context()).await;
    running
        .add(part("note", &["bad"], 0, plain), context())
        .await;
    assert_eq!(running.adds().count(), 4);
    assert!(running.stop("missing").await.is_empty());
    assert_eq!(running.stop("hub").await, ["child", "hub"]);
    let failure = Failure::new("disk.full").with("n", 2);
    assert_eq!(failure.values["n"], "2");
    assert_eq!(host("https://user@files.example/a?x=1"), "files.example");
    assert_eq!(host("files.example"), "files.example");
    assert_eq!(host("https://files.example"), "files.example");
    assert_eq!(host("https://files.example#top"), "files.example");
    assert!(format!("{:?}", ask("https://user@files.example/a")).contains("files.example"));
    assert_eq!(format!("{:?}", Secret("x".into())), "Secret(***)");
    assert!(Sort::default().down);
    assert_eq!(Request::default().method, "GET");
    exercise_fakes().await;
    both_sides_of_an_end().await;
}
