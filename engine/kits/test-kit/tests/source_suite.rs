//! Tests of the shared Source suite: a small correct source, and the same source made wrong in one way at a time.

use std::future::pending;
use std::net::IpAddr;
use std::ops::Range;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{FutureExt, StreamExt, stream};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use xd_core::control::{Budget, Failure, Stop};
use xd_core::lane::{Endpoint, Lane, Lanes, Stream};
use xd_core::resume::Validator;
use xd_core::source::{
    ByteStream, Fit, Item, Managed, ManagedSource, Opened, Probe, RangedSource, Request, Source,
    SourceError, Transfer,
};
use xd_test_kit::{FakeServer, source_suite};

/// The most that the sample reads at once.
const CHUNK: u32 = 8192;

/// The one way in which the sample source is wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flaw {
    /// Not wrong.
    None,
    /// Not wrong, but different: a range of at most 100000 bytes is read before `open` returns, so a cut shows in `open`.
    ReadsSmallRangesFirst,
    /// The probe fails.
    ProbeFails,
    /// Opening a range fails.
    OpenFails,
    /// The probe never ends.
    ProbeHangs,
    /// The probe panics with a fixed text.
    ProbePanics,
    /// The probe gives another name.
    WrongName,
    /// The probe gives another size.
    WrongSize,
    /// The probe says that parts cannot be asked for.
    NotResumable,
    /// The probe does not tell the version of the file.
    ProbeForgetsTheVersion,
    /// Never asks for a range, and says the data starts where the range starts.
    IgnoresRange,
    /// Says the data starts one byte later than it does.
    WrongStart,
    /// Says the data starts where the range starts, also when the server ignored the range.
    LiesAboutIgnoredRange,
    /// Ends the data of a cut connection as if it were complete.
    ForgetsTheCut,
    /// Calls a cut connection a failure that trying again does not help.
    CutIsPermanent,
    /// Never compares the version of the file.
    NeverChanged,
    /// Says the file changed also when it did not.
    AlwaysChanged,
    /// Reads the data in a task that goes on when nobody takes the data any more.
    LeaksTheStream,
    /// Asks the server in a task that goes on when nobody waits for the answer any more.
    LeaksBeforeTheHead,
    /// Connects with the system, not through the lane.
    ConnectsItself,
    /// Looks the name up through the lane, but connects with the system.
    LooksUpThenConnectsItself,
    /// Gives the lane a name instead of an address.
    ConnectsByName,
    /// Reads without asking the budget.
    IgnoresBudget,
    /// Loads the file and writes none of it.
    WritesNothing,
    /// Does not look at the stop at all.
    IgnoresStop,
    /// Looks at the stop only while it reads, not while it waits for the budget.
    IgnoresStopWhileThrottled,
    /// Answers the stop with an error.
    StopIsAnError,
}

#[derive(Clone, Copy)]
struct Sample {
    flaw: Flaw,
    managed: bool,
}

impl Sample {
    const fn ranged(flaw: Flaw) -> Self {
        Self {
            flaw,
            managed: false,
        }
    }

    const fn managed(flaw: Flaw) -> Self {
        Self {
            flaw,
            managed: true,
        }
    }
}

fn transient() -> SourceError {
    SourceError::Transient {
        retry_after_secs: None,
    }
}

/// An answer of a server that is being read: its head, the bytes of the body that came with the head, and the connection.
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    early: Vec<u8>,
    stream: Box<dyn Stream>,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(found, _)| found.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The length of this body.
    fn length(&self) -> u64 {
        let text = self.header("Content-Length");
        text.and_then(|text| text.parse().ok()).unwrap_or(0)
    }

    /// The size of the whole file: from `Content-Range` of a part, or `Content-Length` of the whole.
    fn total(&self) -> Option<u64> {
        let text = if self.status == 206 {
            self.header("Content-Range")?.rsplit('/').next()?
        } else {
            self.header("Content-Length")?
        };
        text.parse().ok()
    }

    /// The first byte of a part, from `Content-Range`.
    fn first(&self) -> Option<u64> {
        let range = self.header("Content-Range")?.strip_prefix("bytes ")?;
        range.split('-').next()?.parse().ok()
    }

    fn version(&self) -> Option<Validator> {
        self.header("ETag").map(|tag| Validator {
            value: tag.to_owned(),
            strong: !tag.starts_with("W/"),
        })
    }
}

struct Link {
    host: String,
    port: u16,
    path: String,
}

fn split(link: &str) -> Link {
    let rest = link.strip_prefix("http://").expect("an http link");
    let (authority, path) = rest.split_once('/').expect("a path");
    let (host, port) = authority.split_once(':').expect("a port");
    Link {
        host: host.to_owned(),
        port: port.parse().expect("a number"),
        path: format!("/{path}"),
    }
}

async fn direct(host: &str, port: u16) -> Result<Box<dyn Stream>, SourceError> {
    let stream = TcpStream::connect((host, port))
        .await
        .map_err(|_| transient())?;
    Ok(Box::new(stream))
}

async fn first_address(lane: &dyn Lane, host: &str) -> Result<IpAddr, SourceError> {
    if let Ok(address) = host.parse::<IpAddr>() {
        return Ok(address);
    }
    let answer = lane.lookup(host).await.map_err(|_| transient())?;
    answer
        .and_then(|addresses| addresses.into_iter().next())
        .ok_or_else(transient)
}

async fn read_reply(mut stream: Box<dyn Stream>) -> Result<Reply, SourceError> {
    let mut head = Vec::new();
    let mut chunk = [0_u8; 1024];
    let end = loop {
        let read = stream.read(&mut chunk).await.map_err(|_| transient())?;
        if read == 0 {
            return Err(transient());
        }
        head.extend_from_slice(&chunk[..read]);
        if let Some(end) = head.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
    };
    let early = head.split_off(end + 4);
    let text = String::from_utf8_lossy(&head).into_owned();
    let mut lines = text.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|number| number.parse().ok())
        .ok_or_else(transient)?;
    let headers = lines
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    Ok(Reply {
        status,
        headers,
        early,
        stream,
    })
}

/// What the sample does when the connection ends before the body is whole.
#[derive(Clone, Copy)]
enum Cut {
    Transient,
    Permanent,
    Forgotten,
}

/// The body of an answer: what is left of it, and the connection to read it from.
struct Body {
    stream: Box<dyn Stream>,
    early: Vec<u8>,
    left: u64,
    done: bool,
    cut: Cut,
}

impl Body {
    fn of(reply: Reply, flaw: Flaw) -> Self {
        let cut = match flaw {
            Flaw::ForgetsTheCut => Cut::Forgotten,
            Flaw::CutIsPermanent => Cut::Permanent,
            _ => Cut::Transient,
        };
        let left = reply.length();
        Self {
            stream: reply.stream,
            early: reply.early,
            left,
            done: false,
            cut,
        }
    }

    /// The next bytes, at most `most`; `None` at the end of the body.
    async fn next(&mut self, most: u32) -> Option<Result<Bytes, SourceError>> {
        if self.done || self.left == 0 {
            return None;
        }
        if !self.early.is_empty() {
            return Some(Ok(self.take_early(most)));
        }
        let size = u64::from(most).min(self.left);
        let mut buffer = vec![0_u8; usize::try_from(size).expect("a size")];
        let read = self.stream.read(&mut buffer).await.unwrap_or(0);
        if read == 0 {
            self.done = true;
            return self.ended_early();
        }
        buffer.truncate(read);
        self.left -= read as u64;
        Some(Ok(Bytes::from(buffer)))
    }

    fn take_early(&mut self, most: u32) -> Bytes {
        let size = self.early.len().min(most as usize);
        let part: Vec<u8> = self.early.drain(..size).collect();
        self.left -= size as u64;
        Bytes::from(part)
    }

    fn ended_early(&self) -> Option<Result<Bytes, SourceError>> {
        match self.cut {
            Cut::Forgotten => None,
            Cut::Permanent => Some(Err(SourceError::Permanent(Failure::new("test.cut")))),
            Cut::Transient => Some(Err(transient())),
        }
    }
}

fn plain(body: Body) -> ByteStream {
    stream::unfold(body, |mut body| async move {
        body.next(CHUNK).await.map(|part| (part, body))
    })
    .boxed()
}

/// The data goes through a task that reads for itself, and that does not notice that nobody takes the data any more.
fn pumped(body: Body) -> ByteStream {
    let (sender, receiver) = mpsc::channel(1);
    tokio::spawn(async move {
        let mut body = body;
        while let Some(part) = body.next(CHUNK).await {
            if sender.send(part).await.is_err() {
                break;
            }
        }
    });
    stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|part| (part, receiver))
    })
    .boxed()
}

/// The most that `ReadsSmallRangesFirst` reads before it returns.
const SMALL: u64 = 100_000;

/// The whole body is read now: a cut ends the call, and the data is in memory.
async fn buffered(mut body: Body) -> Result<ByteStream, SourceError> {
    let mut all = Vec::new();
    while let Some(part) = body.next(CHUNK).await {
        all.extend_from_slice(&part?);
    }
    Ok(stream::iter([Ok(Bytes::from(all))]).boxed())
}

impl Sample {
    /// Connects the way the flaw says.
    async fn reach(&self, lane: &dyn Lane, target: &Link) -> Result<Box<dyn Stream>, SourceError> {
        match self.flaw {
            Flaw::ConnectsItself => direct(&target.host, target.port).await,
            Flaw::ConnectsByName => {
                let to = Endpoint {
                    host: target.host.clone(),
                    port: target.port,
                };
                lane.connect(&to).await.map_err(|_| transient())
            }
            Flaw::LooksUpThenConnectsItself => {
                let address = first_address(lane, &target.host).await?;
                direct(&address.to_string(), target.port).await
            }
            _ => {
                let address = first_address(lane, &target.host).await?;
                let to = Endpoint {
                    host: address.to_string(),
                    port: target.port,
                };
                lane.connect(&to).await.map_err(|_| transient())
            }
        }
    }

    /// Connects and sends the request, with a range when there is one.
    async fn ask(
        &self,
        lane: &dyn Lane,
        link: &str,
        range: Option<Range<u64>>,
    ) -> Result<Box<dyn Stream>, SourceError> {
        let target = split(link);
        let mut stream = self.reach(lane, &target).await?;
        let part = range.map_or(String::new(), |range| {
            format!("Range: bytes={}-{}\r\n", range.start, range.end - 1)
        });
        let request = format!(
            "GET {} HTTP/1.1\r\nHost: {}:{}\r\n{part}Connection: close\r\n\r\n",
            target.path, target.host, target.port
        );
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|_| transient())?;
        Ok(stream)
    }

    async fn get(
        &self,
        lane: &dyn Lane,
        link: &str,
        range: Option<Range<u64>>,
    ) -> Result<Reply, SourceError> {
        let stream = self.ask(lane, link, range).await?;
        read_reply(stream).await
    }

    async fn probe_link(&self, req: &Request, lane: &dyn Lane) -> Result<Probe, SourceError> {
        match self.flaw {
            Flaw::ProbeFails => return Err(SourceError::Permanent(Failure::new("test.broken"))),
            Flaw::ProbeHangs => pending().await,
            Flaw::ProbePanics => panic!("the probe broke"),
            _ => {}
        }
        let asked = (self.flaw != Flaw::IgnoresRange).then_some(0..1);
        let reply = self.get(lane, &req.link, asked).await?;
        let name = req.link.rsplit('/').next().unwrap_or_default();
        let extra = u64::from(self.flaw == Flaw::WrongSize);
        let item = Item {
            name: if self.flaw == Flaw::WrongName {
                "other.bin".to_owned()
            } else {
                name.to_owned()
            },
            size: reply.total().map(|size| size + extra),
            validator: reply
                .version()
                .filter(|_| self.flaw != Flaw::ProbeForgetsTheVersion),
            modified: None,
            content_type: None,
            digests: Vec::new(),
            mirrors: Vec::new(),
        };
        Ok(Probe {
            items: vec![item],
            resumable: self.flaw != Flaw::NotResumable,
        })
    }

    /// Where the first byte that arrives is, as the sample tells it.
    fn start(&self, reply: &Reply, range: &Range<u64>) -> u64 {
        match (reply.status, self.flaw) {
            (206, Flaw::WrongStart) => range.start + 1,
            (206, _) => reply.first().unwrap_or(0),
            (_, Flaw::IgnoresRange | Flaw::LiesAboutIgnoredRange) => range.start,
            _ => 0,
        }
    }

    fn compare(&self, item: &Item, version: Option<&Validator>) -> Result<(), SourceError> {
        match (self.flaw, item.validator.as_ref(), version) {
            (Flaw::NeverChanged, ..) => Ok(()),
            (Flaw::AlwaysChanged, Some(_), _) => Err(SourceError::Changed),
            (_, Some(old), Some(new)) if old.value != new.value => Err(SourceError::Changed),
            _ => Ok(()),
        }
    }
}

#[async_trait]
impl Source for Sample {
    fn id(&self) -> &str {
        "sample"
    }

    fn fit(&self, req: &Request) -> Fit {
        if req.link.starts_with("http://") {
            Fit::Generic
        } else {
            Fit::No
        }
    }

    async fn probe(&self, req: &Request, lane: &dyn Lane) -> Result<Probe, SourceError> {
        self.probe_link(req, lane).await
    }

    fn transfer(&self) -> Transfer<'_> {
        if self.managed {
            Transfer::Managed(self)
        } else {
            Transfer::Ranged(self)
        }
    }
}

#[async_trait]
impl RangedSource for Sample {
    async fn open(
        &self,
        req: &Request,
        item: &Item,
        range: Range<u64>,
        lane: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        if self.flaw == Flaw::OpenFails {
            return Err(SourceError::Permanent(Failure::new("test.broken")));
        }
        let asked = (self.flaw != Flaw::IgnoresRange).then(|| range.clone());
        let stream = self.ask(lane, &req.link, asked).await?;
        let reply = if self.flaw == Flaw::LeaksBeforeTheHead {
            tokio::spawn(read_reply(stream)).await.expect("the task")?
        } else {
            read_reply(stream).await?
        };
        let version = reply.version();
        self.compare(item, version.as_ref())?;
        let start = self.start(&reply, &range);
        let size = reply.total();
        let body = Body::of(reply, self.flaw);
        let small = range.end - range.start <= SMALL;
        let stream = match self.flaw {
            Flaw::LeaksTheStream => pumped(body),
            Flaw::ReadsSmallRangesFirst if small => buffered(body).await?,
            _ => plain(body),
        };
        Ok(Opened {
            stream,
            start,
            size,
            validator: version,
        })
    }
}

/// What a managed source meets when it waits.
enum Turn {
    Stopped,
    Ended,
    Data(Result<Bytes, SourceError>),
}

impl Sample {
    /// Takes budget the way the flaw says. `None`: the stop came first.
    async fn grant(&self, budget: &dyn Budget, stop: &mut Stop) -> Option<u32> {
        match self.flaw {
            Flaw::IgnoresBudget => Some(CHUNK),
            Flaw::IgnoresStop | Flaw::IgnoresStopWhileThrottled => Some(budget.take(CHUNK).await),
            _ => tokio::select! {
                () = stop.wait() => None,
                got = budget.take(CHUNK) => Some(got),
            },
        }
    }

    /// Reads the way the flaw says.
    async fn turn(&self, body: &mut Body, grant: u32, stop: &mut Stop) -> Turn {
        let data = match self.flaw {
            Flaw::IgnoresStop => body.next(grant).await,
            _ => tokio::select! {
                () = stop.wait() => return Turn::Stopped,
                data = body.next(grant) => data,
            },
        };
        data.map_or(Turn::Ended, Turn::Data)
    }

    fn stopped(&self) -> Result<(), SourceError> {
        if self.flaw == Flaw::StopIsAnError {
            Err(transient())
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl ManagedSource for Sample {
    async fn run(
        &self,
        req: &Request,
        lanes: &dyn Lanes,
        cx: Managed<'_>,
    ) -> Result<(), SourceError> {
        let lane = lanes.allowed().into_iter().next().ok_or_else(transient)?;
        let _ = lanes.changed().now_or_never();
        let reply = self.get(lane.as_ref(), &req.link, None).await?;
        let mut body = Body::of(reply, self.flaw);
        let mut stop = cx.stop;
        let mut at = 0_u64;
        loop {
            let Some(grant) = self.grant(cx.budget, &mut stop).await else {
                return self.stopped();
            };
            let data = match self.turn(&mut body, grant, &mut stop).await {
                Turn::Stopped => return self.stopped(),
                Turn::Ended => break,
                Turn::Data(data) => data?,
            };
            let size = data.len() as u64;
            if self.flaw != Flaw::WritesNothing {
                cx.ws.write_at(0, at, data).await?;
            }
            at += size;
        }
        cx.ws.finished(0).await?;
        cx.ws.save_state(1, Bytes::from_static(b"done")).await?;
        cx.ws.read_at(0, 0, 4).await?;
        Ok(())
    }
}

async fn run(sample: Sample) {
    source_suite(move |_server: &FakeServer| Arc::new(sample)).await;
}

#[tokio::test]
async fn a_correct_source_passes_ac1() {
    run(Sample::ranged(Flaw::None)).await;
}

#[tokio::test]
#[should_panic(expected = "exact_range")]
async fn a_source_that_ignores_the_range_fails_exact_range_ac2() {
    run(Sample::ranged(Flaw::IgnoresRange)).await;
}

#[tokio::test]
async fn test_a_correct_managed_source_passes() {
    run(Sample::managed(Flaw::None)).await;
}

#[tokio::test]
async fn test_a_source_that_reads_small_ranges_before_it_opens_passes() {
    run(Sample::ranged(Flaw::ReadsSmallRangesFirst)).await;
}

#[tokio::test]
#[should_panic(expected = "exact_range: opening a range failed")]
async fn test_an_open_that_fails_fails_exact_range() {
    run(Sample::ranged(Flaw::OpenFails)).await;
}

#[tokio::test]
#[should_panic(expected = "probe_name_and_size: ")]
async fn test_a_probe_that_fails_fails_probe_name_and_size() {
    run(Sample::ranged(Flaw::ProbeFails)).await;
}

#[tokio::test]
#[should_panic(expected = "probe_name_and_size: ")]
async fn test_a_probe_with_another_name_fails_probe_name_and_size() {
    run(Sample::ranged(Flaw::WrongName)).await;
}

#[tokio::test]
#[should_panic(expected = "probe_name_and_size: ")]
async fn test_a_probe_with_another_size_fails_probe_name_and_size() {
    run(Sample::ranged(Flaw::WrongSize)).await;
}

#[tokio::test]
#[should_panic(expected = "probe_name_and_size: ")]
async fn test_a_probe_that_says_no_parts_fails_probe_name_and_size() {
    run(Sample::ranged(Flaw::NotResumable)).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "probe_name_and_size: probing took longer")]
async fn test_a_probe_that_never_ends_fails_by_the_name_of_the_case() {
    run(Sample::ranged(Flaw::ProbeHangs)).await;
}

#[tokio::test]
#[should_panic(expected = "probe_name_and_size: the probe broke")]
async fn test_a_probe_that_panics_fails_by_the_name_of_the_case() {
    run(Sample::ranged(Flaw::ProbePanics)).await;
}

#[tokio::test]
#[should_panic(expected = "exact_range: ")]
async fn test_a_range_that_starts_one_byte_late_fails_exact_range() {
    run(Sample::ranged(Flaw::WrongStart)).await;
}

#[tokio::test]
#[should_panic(expected = "ignored_range_is_reported: ")]
async fn test_an_ignored_range_that_is_not_reported_fails_the_case() {
    run(Sample::ranged(Flaw::LiesAboutIgnoredRange)).await;
}

#[tokio::test]
#[should_panic(expected = "cut_is_transient: ")]
async fn test_a_cut_that_ends_the_data_cleanly_fails_cut_is_transient() {
    run(Sample::ranged(Flaw::ForgetsTheCut)).await;
}

#[tokio::test]
#[should_panic(expected = "cut_is_transient: ")]
async fn test_a_cut_that_is_permanent_fails_cut_is_transient() {
    run(Sample::ranged(Flaw::CutIsPermanent)).await;
}

#[tokio::test]
#[should_panic(expected = "changed_file_is_changed: ")]
async fn test_a_source_that_does_not_compare_versions_fails_changed_file_is_changed() {
    run(Sample::ranged(Flaw::NeverChanged)).await;
}

#[tokio::test]
#[should_panic(expected = "changed_file_is_changed: ")]
async fn test_a_source_that_always_says_changed_fails_changed_file_is_changed() {
    run(Sample::ranged(Flaw::AlwaysChanged)).await;
}

#[tokio::test]
#[should_panic(expected = "changed_file_is_changed: ")]
async fn test_a_probe_without_the_version_fails_changed_file_is_changed() {
    run(Sample::ranged(Flaw::ProbeForgetsTheVersion)).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "stop_within_1_s: ")]
async fn test_a_stream_that_goes_on_after_it_is_dropped_fails_stop_within_1_s() {
    run(Sample::ranged(Flaw::LeaksTheStream)).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "stop_within_1_s: ")]
async fn test_an_open_that_goes_on_after_it_is_dropped_fails_stop_within_1_s() {
    run(Sample::ranged(Flaw::LeaksBeforeTheHead)).await;
}

#[tokio::test]
#[should_panic(expected = "no_other_connection_than_the_lane: ")]
async fn test_a_source_that_connects_itself_fails_no_other_connection() {
    run(Sample::ranged(Flaw::ConnectsItself)).await;
}

#[tokio::test]
#[should_panic(expected = "no_other_connection_than_the_lane: ")]
async fn test_a_source_that_connects_itself_after_the_lookup_fails_no_other_connection() {
    run(Sample::ranged(Flaw::LooksUpThenConnectsItself)).await;
}

#[tokio::test]
#[should_panic(expected = "no_other_connection_than_the_lane: ")]
async fn test_a_source_that_gives_the_lane_a_name_fails_no_other_connection() {
    run(Sample::ranged(Flaw::ConnectsByName)).await;
}

#[tokio::test]
#[should_panic(expected = "budget_is_asked: ")]
async fn test_a_managed_source_that_does_not_ask_the_budget_fails_budget_is_asked() {
    run(Sample::managed(Flaw::IgnoresBudget)).await;
}

#[tokio::test]
#[should_panic(expected = "budget_is_asked: ")]
async fn test_a_managed_source_that_writes_nothing_fails_budget_is_asked() {
    run(Sample::managed(Flaw::WritesNothing)).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "stop_within_1_s: ")]
async fn test_a_managed_source_that_ignores_the_stop_fails_stop_within_1_s() {
    run(Sample::managed(Flaw::IgnoresStop)).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "stop_within_1_s: ")]
async fn test_a_managed_source_that_ignores_the_stop_while_throttled_fails_stop_within_1_s() {
    run(Sample::managed(Flaw::IgnoresStopWhileThrottled)).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "stop_within_1_s: ")]
async fn test_a_managed_source_that_answers_the_stop_with_an_error_fails_stop_within_1_s() {
    run(Sample::managed(Flaw::StopIsAnError)).await;
}
