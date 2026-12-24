//! The shared suite for every Source.
//!
//! The suite starts a fake server with one file, asks the caller for a source that fits it, and
//! gives that source a lane of its own that writes down every connection. It never uses the
//! Internet. The cases run with the real clock, one after the other, each with a new server:
//!
//! - `probe_name_and_size`: the probe gives one file with the name of the link, its size, and says
//!   that parts can be asked for.
//! - `exact_range`: a range comes as the bytes of exactly that range, and the server was asked for
//!   exactly that range. Ranged sources only.
//! - `ignored_range_is_reported`: when the server sends the whole file, the data starts at byte 0.
//!   Ranged sources only.
//! - `cut_is_transient`: a connection that is cut in the data ends with a `Transient` error, never
//!   with a clean end. Ranged sources only.
//! - `changed_file_is_changed`: another version of the file is `Changed`, the same version is not.
//!   Ranged sources only.
//! - `stop_within_1_s`: a ranged source lets go of its connection within one second after the data,
//!   or the wait for the answer, is dropped; a managed source ends within one second after its stop,
//!   also while the data does not come and while the budget gives nothing.
//! - `budget_is_asked`: a managed source asks the budget before it reads and never writes more than
//!   the budget gave. A ranged source has no budget: the core asks it for the data.
//! - `no_other_connection_than_the_lane`: the link names a host that only the lane can find, and
//!   every request the server sees came through a connection of the lane.
//!
//! A failure names the case in its text, also a panic inside the source.

use std::future::pending;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::ops::Range;
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::future::{Either, select};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use xd_core::control::{Budget, Stop};
use xd_core::lane::{Endpoint, Lane, LaneError, Lanes, Stream};
use xd_core::resume::Validator;
use xd_core::source::{
    ByteStream, Item, Managed, ManagedSource, Opened, Probe, RangedSource, Request, Source,
    SourceError, Transfer, Workspace,
};

use crate::server::{Act, FakeServer};
use crate::suite::{check, fail, run_case, within};

/// What the suite gets from its caller: the source, made for the server of one case.
type Make<'a> = &'a dyn Fn(&FakeServer) -> Arc<dyn Source>;

const SEED: u64 = 118;
const PATH: &str = "/files/data.bin";
const NAME: &str = "data.bin";
const LENGTH: u64 = 64 * 1024;
/// A part in the middle of the file.
const PART: Range<u64> = 10_000..20_000;
/// How much of a part a cut connection delivers.
const CUT: u64 = 100;
/// A name that only the lane of the suite can turn into the address of the server.
const ALIAS: &str = "files.example.test";
/// The most that the budget of the suite gives at once.
const GRANT: u32 = 4096;
/// The size of the file that a silent server promises, and how much of it the server sends.
const PROMISED: u64 = 1_000_000;
const SENT: usize = 100;
/// The time a source has to let go, or to end, after it is dropped or told to stop.
const ONE_SECOND: Duration = Duration::from_secs(1);
/// The time the suite gives a source to reach the place where it waits, before the source is dropped or told to stop.
const SETTLE: Duration = Duration::from_millis(100);
const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// Runs the eight cases of the Source suite. `make` gives the source for the server of a case.
///
/// # Panics
/// With the name of the first case that fails, and why.
pub async fn source_suite(make: impl Fn(&FakeServer) -> Arc<dyn Source>) {
    run_all(&make).await;
}

async fn run_all(make: Make<'_>) {
    run_case("probe_name_and_size", probe_name_and_size(make)).await;
    run_case("exact_range", exact_range(make)).await;
    run_case("ignored_range_is_reported", ignored_range_is_reported(make)).await;
    run_case("cut_is_transient", cut_is_transient(make)).await;
    run_case("changed_file_is_changed", changed_file_is_changed(make)).await;
    run_case("stop_within_1_s", stop_within_1_s(make)).await;
    run_case("budget_is_asked", budget_is_asked(make)).await;
    run_case(
        "no_other_connection_than_the_lane",
        no_other_connection_than_the_lane(make),
    )
    .await;
}

/// The probe gives one file with the name of the link, its size, and a way to ask for parts.
async fn probe_name_and_size(make: Make<'_>) {
    let world = World::new(make).await;
    let probe = world.probe(&world.request()).await;
    let count = probe.items.len();
    check(
        count == 1,
        &format!("the probe of one file gave {count} items"),
    );
    check(
        probe.resumable,
        "the server sends parts, but the probe says it does not",
    );
    let item = &probe.items[0];
    check(
        item.name == NAME,
        &format!("the name is {:?}, but the link ends in {NAME:?}", item.name),
    );
    check(
        item.size == Some(LENGTH),
        &format!(
            "the size is {:?}, but the file has {LENGTH} bytes",
            item.size
        ),
    );
}

/// A range comes as the bytes of exactly that range, and the server is asked for exactly that range.
async fn exact_range(make: Make<'_>) {
    let world = World::new(make).await;
    let Some(ranged) = ranged(&*world.source) else {
        return;
    };
    let req = world.request();
    let item = world.item(&req).await;
    let whole = world.whole(ranged, &req, &item).await;
    let opened = world.opened(ranged, &req, &item, PART).await;
    check(
        opened.start == PART.start,
        &format!(
            "the data starts at byte {}, but the range starts at byte {}",
            opened.start, PART.start
        ),
    );
    check(
        opened.size == Some(LENGTH),
        &format!(
            "the source says the file has {:?} bytes, but it has {LENGTH}",
            opened.size
        ),
    );
    let data = drain(opened.stream).await;
    check(
        data.error.is_none(),
        &format!("the range ended with an error: {:?}", data.error),
    );
    check(
        data.bytes == part_of(&whole),
        "the bytes of the range are not the bytes of the file at that place",
    );
    let asked = world.last_range();
    check(
        asked == Some(PART),
        &format!("the server was asked for {asked:?}, not for exactly the range"),
    );
}

/// A server that sends the whole file for a range is reported: the data starts at byte 0.
async fn ignored_range_is_reported(make: Make<'_>) {
    let world = World::new(make).await;
    let Some(ranged) = ranged(&*world.source) else {
        return;
    };
    let req = world.request();
    let item = world.item(&req).await;
    world.server.script(PATH, vec![Act::IgnoreRange]);
    let opened = world.opened(ranged, &req, &item, PART).await;
    check(
        opened.start == 0,
        &format!(
            "the server sent the whole file, but the source says the data starts at byte {}",
            opened.start
        ),
    );
    let data = drain(opened.stream).await;
    check(
        data.error.is_none(),
        &format!("the data ended with an error: {:?}", data.error),
    );
    check(
        sha256(&data.bytes) == world.sha,
        "what the source gave for an ignored range is not the whole file",
    );
}

/// A connection that is cut in the data ends with a failure that is worth another try.
async fn cut_is_transient(make: Make<'_>) {
    let world = World::new(make).await;
    let Some(ranged) = ranged(&*world.source) else {
        return;
    };
    let req = world.request();
    let item = world.item(&req).await;
    let whole = world.whole(ranged, &req, &item).await;
    world.server.script(PATH, vec![Act::CutAfter(CUT)]);
    let cut = match world.open(ranged, &req, &item, PART).await {
        Ok(opened) => drain(opened.stream).await,
        Err(error) => Drained {
            bytes: Vec::new(),
            error: Some(error),
        },
    };
    check(
        matches!(cut.error, Some(SourceError::Transient { .. })),
        &format!(
            "a cut connection must end with a Transient error, not with {:?}",
            cut.error
        ),
    );
    check(
        part_of(&whole).starts_with(&cut.bytes),
        "the bytes before the cut are not the bytes of the file",
    );
}

/// The version that the probe saw is compared with the version of the answer.
async fn changed_file_is_changed(make: Make<'_>) {
    let world = World::new(make).await;
    let Some(ranged) = ranged(&*world.source) else {
        return;
    };
    world.server.headers(PATH, &[("ETag", "\"v1\"")]);
    let req = world.request();
    let item = world.item(&req).await;
    let tag = Validator {
        value: "\"v1\"".to_owned(),
        strong: true,
    };
    check(
        item.validator.as_ref() == Some(&tag),
        &format!(
            "the probe says the version is {:?}, but the server sent the strong tag \"v1\"",
            item.validator
        ),
    );
    let same = world.open(ranged, &req, &item, PART).await;
    check(
        same.is_ok(),
        &format!(
            "the file did not change, but opening a range gave {}",
            outcome(&same)
        ),
    );
    world.server.headers(PATH, &[("ETag", "\"v2\"")]);
    world.server.script(PATH, vec![Act::ChangeFile]);
    let changed = world.open(ranged, &req, &item, PART).await;
    check(
        matches!(changed, Err(SourceError::Changed)),
        &format!(
            "the file changed, but opening a range gave {}",
            outcome(&changed)
        ),
    );
}

/// A source lets go within one second when it is dropped (ranged) or told to stop (managed).
async fn stop_within_1_s(make: Make<'_>) {
    let world = World::new(make).await;
    match world.source.transfer() {
        Transfer::Ranged(ranged) => drop_the_data(&world, ranged).await,
        Transfer::Managed(managed) => stop_the_run(&world, managed).await,
    }
}

/// A managed source asks the budget before it reads, and never writes more than the budget gave.
async fn budget_is_asked(make: Make<'_>) {
    let world = World::new(make).await;
    let Some(managed) = managed(&*world.source) else {
        return;
    };
    let loaded = load(managed, &world.wire, &world.request().link).await;
    check(
        sha256(&loaded.shelf.bytes(0)) == world.sha,
        "the file that the source wrote is not the file of the server",
    );
    let (asked, given, written) = (
        loaded.meter.asked(),
        loaded.meter.given(),
        loaded.shelf.written(),
    );
    check(asked > 0, "the source never asked the budget");
    check(
        written <= given,
        &format!("the source wrote {written} bytes, but the budget gave only {given}"),
    );
}

/// The link names a host that only the lane can find, and every request came through the lane.
async fn no_other_connection_than_the_lane(make: Make<'_>) {
    let world = World::new(make).await;
    let req = world.request_by_name();
    let item = world.item(&req).await;
    let file = match world.source.transfer() {
        Transfer::Ranged(ranged) => world.whole(ranged, &req, &item).await,
        Transfer::Managed(managed) => load(managed, &world.wire, &req.link).await.shelf.bytes(0),
    };
    check(
        sha256(&file) == world.sha,
        "the file did not arrive through the lane",
    );
    let seen = world.server.requests.lock().unwrap().len();
    let connects = world.wire.connects();
    check(
        seen <= connects,
        &format!(
            "the server saw {seen} requests, but the lane {:?} opened only {connects} connections",
            world.wire.id()
        ),
    );
}

/// A ranged source that is dropped lets go of its connection, in the data and before the answer.
async fn drop_the_data(world: &World, ranged: &dyn RangedSource) {
    let silent = Silent::start(Silence::InTheBody).await;
    let req = request(&silent.link());
    let item = promised_item();
    let opened = world.opened(ranged, &req, &item, 0..PROMISED).await;
    sleep(SETTLE).await;
    drop(opened);
    check(
        silent.closed_within(ONE_SECOND).await,
        "the connection was still open one second after the data was dropped",
    );

    let silent = Silent::start(Silence::BeforeTheHead).await;
    let req = request(&silent.link());
    let still_waiting = {
        let waiting = pin!(ranged.open(&req, &item, 0..PROMISED, &*world.wire));
        let asked = pin!(silent.watch.arrived.notified());
        matches!(select(waiting, asked).await, Either::Right(_))
    };
    check(
        still_waiting,
        "open gave an answer, but the silent server had sent nothing",
    );
    check(
        silent.closed_within(ONE_SECOND).await,
        "the connection was still open one second after the wait for the answer was dropped",
    );
}

/// A managed source that is stopped ends within one second: while the data does not come, and
/// while the budget gives nothing.
async fn stop_the_run(world: &World, managed: &dyn ManagedSource) {
    let silent = Silent::start(Silence::InTheBody).await;
    let meter = Meter::new(false);
    let started = &silent.watch.arrived;
    stopped_in_time(managed, &world.wire, &silent.link(), &meter, started).await;
    check(
        silent.closed_within(ONE_SECOND).await,
        "the connection was still open one second after the source had ended",
    );
    let meter = Meter::new(true);
    let link = world.request().link;
    stopped_in_time(managed, &world.wire, &link, &meter, &meter.first).await;
}

/// Runs `managed` until `started` says that it is at work, tells it to stop after a moment, and
/// gives it one second.
async fn stopped_in_time(
    managed: &dyn ManagedSource,
    wire: &Arc<Wire>,
    link: &str,
    meter: &Meter,
    started: &Notify,
) {
    let shelf = Shelf::default();
    let (stop, listen) = watch::channel(false);
    let lanes = Only(Arc::clone(wire));
    let req = request(link);
    let run = managed.run(
        &req,
        &lanes,
        Managed {
            ws: &shelf,
            budget: meter,
            stop: Stop(listen),
            saved: None,
        },
    );
    let told = async {
        within("the source starting to work", started.notified()).await;
        sleep(SETTLE).await;
        let _ = stop.send(true);
        sleep(ONE_SECOND).await;
    };
    match select(pin!(run), pin!(told)).await {
        Either::Left((ended, _)) => check(
            ended.is_ok(),
            &format!("the source answered the stop with an error: {ended:?}"),
        ),
        Either::Right(_) => fail("the source did not end within 1 s after it was told to stop"),
    }
}

/// Runs a managed source to its end with a budget that gives, and returns what it wrote and asked.
async fn load(managed: &dyn ManagedSource, wire: &Arc<Wire>, link: &str) -> Loaded {
    let shelf = Shelf::default();
    let meter = Meter::new(false);
    let (_stop, listen) = watch::channel(false);
    let lanes = Only(Arc::clone(wire));
    let req = request(link);
    let run = managed.run(
        &req,
        &lanes,
        Managed {
            ws: &shelf,
            budget: &meter,
            stop: Stop(listen),
            saved: None,
        },
    );
    let ended = within("loading the file", run).await;
    check(
        ended.is_ok(),
        &format!("the source did not load the file: {ended:?}"),
    );
    Loaded { shelf, meter }
}

struct Loaded {
    shelf: Shelf,
    meter: Meter,
}

fn ranged(source: &dyn Source) -> Option<&dyn RangedSource> {
    match source.transfer() {
        Transfer::Ranged(ranged) => Some(ranged),
        Transfer::Managed(_) => None,
    }
}

fn managed(source: &dyn Source) -> Option<&dyn ManagedSource> {
    match source.transfer() {
        Transfer::Managed(managed) => Some(managed),
        Transfer::Ranged(_) => None,
    }
}

fn request(link: &str) -> Request {
    Request {
        link: link.to_owned(),
        ..Request::default()
    }
}

/// The file that a silent server promises, as the probe would have described it.
fn promised_item() -> Item {
    Item {
        name: "silent.bin".to_owned(),
        size: Some(PROMISED),
        validator: None,
        modified: None,
        content_type: None,
        digests: Vec::new(),
        mirrors: Vec::new(),
    }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// The bytes of `PART` in `whole`.
fn part_of(whole: &[u8]) -> &[u8] {
    &whole[PART.start as usize..PART.end as usize]
}

fn outcome(answer: &Result<Opened, SourceError>) -> String {
    match answer {
        Ok(_) => "a stream of data".to_owned(),
        Err(error) => format!("{error:?}"),
    }
}

/// What came out of a stream: the bytes up to its end or its first error.
struct Drained {
    bytes: Vec<u8>,
    error: Option<SourceError>,
}

async fn drain(mut stream: ByteStream) -> Drained {
    let mut bytes = Vec::new();
    while let Some(part) = within("reading the data", stream.next()).await {
        match part {
            Ok(chunk) => bytes.extend_from_slice(&chunk),
            Err(error) => {
                return Drained {
                    bytes,
                    error: Some(error),
                };
            }
        }
    }
    Drained { bytes, error: None }
}

/// One case: a fake server with one file, the source made for it, and the lane that the suite gives the source.
struct World {
    server: FakeServer,
    source: Arc<dyn Source>,
    wire: Arc<Wire>,
    sha: [u8; 32],
}

impl World {
    async fn new(make: Make<'_>) -> Self {
        let server = FakeServer::start(SEED).await;
        let sha = server.file(PATH, LENGTH);
        let source = make(&server);
        Self {
            server,
            source,
            wire: Arc::new(Wire::default()),
            sha,
        }
    }

    fn request(&self) -> Request {
        request(&format!("{}{PATH}", self.server.url))
    }

    /// The same link, with a host name that only the lane can turn into an address.
    fn request_by_name(&self) -> Request {
        let url = self.server.url.replace("127.0.0.1", ALIAS);
        request(&format!("{url}{PATH}"))
    }

    async fn probe(&self, req: &Request) -> Probe {
        match within("probing", self.source.probe(req, &*self.wire)).await {
            Ok(probe) => probe,
            Err(error) => fail(&format!("the probe failed: {error:?}")),
        }
    }

    /// The one item of the probe.
    async fn item(&self, req: &Request) -> Item {
        let mut probe = self.probe(req).await;
        let count = probe.items.len();
        check(
            count == 1,
            &format!("the probe of one file gave {count} items"),
        );
        probe.items.remove(0)
    }

    async fn open(
        &self,
        ranged: &dyn RangedSource,
        req: &Request,
        item: &Item,
        range: Range<u64>,
    ) -> Result<Opened, SourceError> {
        within(
            "opening a range",
            ranged.open(req, item, range, &*self.wire),
        )
        .await
    }

    async fn opened(
        &self,
        ranged: &dyn RangedSource,
        req: &Request,
        item: &Item,
        range: Range<u64>,
    ) -> Opened {
        match self.open(ranged, req, item, range).await {
            Ok(opened) => opened,
            Err(error) => fail(&format!("opening a range failed: {error:?}")),
        }
    }

    /// The whole file in one range, checked against the file of the server.
    async fn whole(&self, ranged: &dyn RangedSource, req: &Request, item: &Item) -> Vec<u8> {
        let opened = self.opened(ranged, req, item, 0..LENGTH).await;
        let data = drain(opened.stream).await;
        check(
            data.error.is_none(),
            &format!(
                "loading the whole file ended with an error: {:?}",
                data.error
            ),
        );
        check(
            sha256(&data.bytes) == self.sha,
            "the whole file that the source loaded is not the file of the server",
        );
        data.bytes
    }

    /// The range of the last request that the server has seen.
    fn last_range(&self) -> Option<Range<u64>> {
        let seen = self.server.requests.lock().unwrap();
        seen.last().and_then(|request| request.range.clone())
    }
}

/// The lane that the suite gives to the source: a plain connection to the address it is asked for.
/// Every name is the server of the suite, so only the lane can find it.
#[derive(Default)]
struct Wire {
    connects: AtomicUsize,
}

impl Wire {
    fn connects(&self) -> usize {
        self.connects.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl Lane for Wire {
    fn id(&self) -> &str {
        "suite"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(Some(vec![LOOPBACK]))
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        let address = to
            .host
            .parse::<IpAddr>()
            .map_err(|_| LaneError::Unreachable)?;
        self.connects.fetch_add(1, Ordering::SeqCst);
        let stream = TcpStream::connect(SocketAddr::new(address, to.port))
            .await
            .expect("the server of the suite is listening");
        Ok(Box::new(stream))
    }
}

/// The only lane that a managed source may use.
struct Only(Arc<Wire>);

#[async_trait]
impl Lanes for Only {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        let lane: Arc<dyn Lane> = self.0.clone();
        vec![lane]
    }

    async fn changed(&self) {
        pending::<()>().await;
    }
}

/// The budget that the suite gives to a managed source. It counts what is asked and given, or gives nothing.
struct Meter {
    hold: bool,
    asked: AtomicUsize,
    given: AtomicUsize,
    first: Notify,
}

impl Meter {
    fn new(hold: bool) -> Self {
        Self {
            hold,
            asked: AtomicUsize::new(0),
            given: AtomicUsize::new(0),
            first: Notify::new(),
        }
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    fn given(&self) -> usize {
        self.given.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl Budget for Meter {
    async fn take(&self, want: u32) -> u32 {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.first.notify_one();
        if self.hold {
            pending::<()>().await;
        }
        let given = want.min(GRANT);
        self.given.fetch_add(given as usize, Ordering::SeqCst);
        given
    }
}

/// The workspace that the suite gives to a managed source: it keeps what is written.
#[derive(Default)]
struct Shelf {
    writes: Mutex<Vec<(usize, u64, Bytes)>>,
}

impl Shelf {
    /// What was written to one item, put together.
    fn bytes(&self, item: usize) -> Vec<u8> {
        let writes = self.writes.lock().unwrap();
        let mut whole = Vec::new();
        for (_, offset, data) in writes.iter().filter(|write| write.0 == item) {
            let start = *offset as usize;
            whole.resize(whole.len().max(start + data.len()), 0);
            whole[start..start + data.len()].copy_from_slice(data);
        }
        whole
    }

    /// How many bytes were written, rewrites included.
    fn written(&self) -> usize {
        let writes = self.writes.lock().unwrap();
        writes.iter().map(|write| write.2.len()).sum()
    }
}

#[async_trait]
impl Workspace for Shelf {
    async fn write_at(&self, item: usize, offset: u64, data: Bytes) -> Result<(), SourceError> {
        self.writes.lock().unwrap().push((item, offset, data));
        Ok(())
    }

    async fn read_at(&self, item: usize, offset: u64, len: u32) -> Result<Bytes, SourceError> {
        let whole = self.bytes(item);
        let from = (offset as usize).min(whole.len());
        let to = from.saturating_add(len as usize).min(whole.len());
        Ok(Bytes::copy_from_slice(&whole[from..to]))
    }

    async fn finished(&self, _item: usize) -> Result<(), SourceError> {
        Ok(())
    }

    async fn save_state(&self, _version: u32, _state: Bytes) -> Result<(), SourceError> {
        Ok(())
    }
}

/// Where a silent server stops answering.
#[derive(Clone, Copy)]
enum Silence {
    /// It reads the request and sends nothing.
    BeforeTheHead,
    /// It sends the head of a large file and its first bytes, and nothing more.
    InTheBody,
}

/// What the tasks of a silent server tell the case.
#[derive(Default)]
struct Watch {
    live: AtomicUsize,
    moved: Notify,
    arrived: Notify,
}

/// A server that goes silent: it reads a request, perhaps sends the start of an answer, and then
/// waits until the client lets go of the connection.
struct Silent {
    port: u16,
    watch: Arc<Watch>,
    task: JoinHandle<()>,
}

impl Silent {
    async fn start(silence: Silence) -> Self {
        let listener = TcpListener::bind(SocketAddr::new(LOOPBACK, 0))
            .await
            .expect("bind the silent server");
        let port = listener
            .local_addr()
            .expect("the port of the silent server")
            .port();
        let watch = Arc::new(Watch::default());
        let task = tokio::spawn(hold_all(listener, silence, Arc::clone(&watch)));
        Self { port, watch, task }
    }

    fn link(&self) -> String {
        format!("http://127.0.0.1:{}/silent.bin", self.port)
    }

    /// Whether every connection that reached the server has been closed by the client within `limit`.
    async fn closed_within(&self, limit: Duration) -> bool {
        let all_gone = async {
            while self.watch.live.load(Ordering::SeqCst) > 0 {
                self.watch.moved.notified().await;
            }
        };
        timeout(limit, all_gone).await.is_ok()
    }
}

impl Drop for Silent {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn hold_all(listener: TcpListener, silence: Silence, watch: Arc<Watch>) {
    loop {
        let (stream, _) = listener.accept().await.expect("accept a connection");
        watch.live.fetch_add(1, Ordering::SeqCst);
        tokio::spawn(hold(stream, silence, Arc::clone(&watch)));
    }
}

async fn hold(mut stream: TcpStream, silence: Silence, watch: Arc<Watch>) {
    let mut request = [0_u8; 4096];
    let _ = stream.read(&mut request).await;
    watch.arrived.notify_one();
    if let Silence::InTheBody = silence {
        let _ = stream.write_all(&begin()).await;
    }
    let _ = tokio::io::copy(&mut stream, &mut tokio::io::sink()).await;
    watch.live.fetch_sub(1, Ordering::SeqCst);
    watch.moved.notify_one();
}

/// The head of an answer that promises a large file, and the first bytes of it.
fn begin() -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {PROMISED}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n"
    );
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(&[b'x'; SENT]);
    bytes
}
