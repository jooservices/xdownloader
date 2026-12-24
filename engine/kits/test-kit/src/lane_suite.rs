//! The shared suite for every Lane.
//!
//! A lane opens one TCP connection to one address and uses no other way. The suite starts a small
//! server of its own, asks the lane for the connections of five cases and counts on the side of
//! the server how many really arrived. Nothing leaves the machine except one attempt to reach an
//! address of the documentation range (RFC 5737) that nobody answers.
//!
//! The cases are `connects`, `refused_is_refused`, `silent_host_is_unreachable_within_10_s`,
//! `name_is_looked_up_through_the_lane` and `two_connections_do_not_disturb`. They run with the
//! real clock. A failure names the case in its text.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep};
use xd_core::lane::{Endpoint, Lane, LaneError, Stream};

use crate::suite::{check, fail, run_case, within};

/// What the suite gets from its caller: a fresh lane for every case.
type Make<'a> = &'a dyn Fn() -> Arc<dyn Lane>;

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
/// An address of the documentation range that no network answers.
const SILENT: &str = "192.0.2.1";
/// What a lane may take to give up on a host that does not answer.
const GIVE_UP: Duration = Duration::from_secs(10);
/// How much later than that is still on time.
const GRACE: Duration = Duration::from_millis(500);
/// How long the suite waits after a connection for a second one to show.
const SETTLE: Duration = Duration::from_millis(100);
const FIRST: &[u8] = b"written on the first";
const SECOND: &[u8] = b"written on the second connection";
const LATER: &[u8] = b"written after the first has gone";

/// Runs the five cases of the Lane suite. `make` gives a fresh lane for every case.
///
/// # Panics
/// With the name of the first case that fails, and why.
pub async fn lane_suite(make: impl Fn() -> Arc<dyn Lane>) {
    run_all(&make).await;
}

async fn run_all(make: Make<'_>) {
    run_case("connects", connects(make)).await;
    run_case("refused_is_refused", refused_is_refused(make)).await;
    run_case(
        "silent_host_is_unreachable_within_10_s",
        silent_host_is_unreachable_within_10_s(make),
    )
    .await;
    run_case(
        "name_is_looked_up_through_the_lane",
        name_is_looked_up_through_the_lane(make),
    )
    .await;
    run_case(
        "two_connections_do_not_disturb",
        two_connections_do_not_disturb(make),
    )
    .await;
}

/// One connection reaches the server, carries bytes both ways and is the only one that arrives.
async fn connects(make: Make<'_>) {
    let echo = Echo::start(LOOPBACK).await;
    let lane = make();
    let mut stream = connected(&*lane, &echo.at(&LOOPBACK.to_string())).await;
    round_trip(&mut *stream, FIRST).await;
    only(&echo, 1).await;
}

/// A port where nobody listens is answered with `Refused`.
async fn refused_is_refused(make: Make<'_>) {
    let to = Endpoint {
        host: LOOPBACK.to_string(),
        port: closed_port().await,
    };
    let lane = make();
    let answer = within("connecting to a closed port", lane.connect(&to)).await;
    let error = answer.err();
    check(
        error == Some(LaneError::Refused),
        &format!("a closed port must be answered with Refused, not with {error:?}"),
    );
}

/// A host that does not answer is `Unreachable`, and the lane does not wait longer than ten seconds.
async fn silent_host_is_unreachable_within_10_s(make: Make<'_>) {
    let to = Endpoint {
        host: SILENT.to_owned(),
        port: 9,
    };
    let lane = make();
    let started = Instant::now();
    let answer = within("connecting to a silent host", lane.connect(&to)).await;
    let waited = started.elapsed();
    let error = answer.err();
    check(
        error == Some(LaneError::Unreachable),
        &format!(
            "a host that does not answer must be answered with Unreachable, not with {error:?}"
        ),
    );
    check(
        waited <= GIVE_UP + GRACE,
        &format!(
            "the lane waited {} ms for a host that does not answer, more than {} s",
            waited.as_millis(),
            GIVE_UP.as_secs()
        ),
    );
}

/// The lane looks `localhost` up itself and connects to what it found, or hands the name on.
/// Either way exactly one connection arrives.
async fn name_is_looked_up_through_the_lane(make: Make<'_>) {
    let lane = make();
    let answer = within("looking localhost up", lane.lookup("localhost")).await;
    let (place, host) = meeting_place(answer);
    let echo = Echo::start(place).await;
    let mut stream = connected(&*lane, &echo.at(&host)).await;
    round_trip(&mut *stream, FIRST).await;
    only(&echo, 1).await;
}

/// Two open connections of one lane keep their own bytes, and one going does not end the other.
async fn two_connections_do_not_disturb(make: Make<'_>) {
    let echo = Echo::start(LOOPBACK).await;
    let lane = make();
    let to = echo.at(&LOOPBACK.to_string());
    let mut one = connected(&*lane, &to).await;
    let mut two = connected(&*lane, &to).await;
    send(&mut *one, FIRST).await;
    send(&mut *two, SECOND).await;
    let back_one = receive(&mut *one, FIRST.len()).await;
    let back_two = receive(&mut *two, SECOND.len()).await;
    check(
        back_one == FIRST,
        "the first connection got bytes that were not written on it",
    );
    check(
        back_two == SECOND,
        "the second connection got bytes that were not written on it",
    );
    drop(one);
    round_trip(&mut *two, LATER).await;
    only(&echo, 2).await;
}

/// Where the server listens, and the host the endpoint names, after the lane answered the lookup of `localhost`.
fn meeting_place(answer: Result<Option<Vec<IpAddr>>, LaneError>) -> (IpAddr, String) {
    match answer {
        Ok(Some(addresses)) => {
            check(
                local_only(&addresses),
                &format!(
                    "the lane answers localhost with {addresses:?}, which is not a local address"
                ),
            );
            let chosen = addresses
                .iter()
                .copied()
                .find(IpAddr::is_ipv4)
                .unwrap_or(addresses[0]);
            (chosen, chosen.to_string())
        }
        Ok(None) => (LOOPBACK, "localhost".to_owned()),
        Err(error) => fail(&format!("looking localhost up failed: {error:?}")),
    }
}

fn local_only(addresses: &[IpAddr]) -> bool {
    !addresses.is_empty() && addresses.iter().all(IpAddr::is_loopback)
}

async fn connected(lane: &dyn Lane, to: &Endpoint) -> Box<dyn Stream> {
    match within("connecting through the lane", lane.connect(to)).await {
        Ok(stream) => stream,
        Err(error) => fail(&format!("connecting through the lane failed: {error:?}")),
    }
}

async fn send(stream: &mut dyn Stream, bytes: &[u8]) {
    let sent = within("sending through the lane", stream.write_all(bytes)).await;
    check(
        sent.is_ok(),
        &format!("the connection of the lane does not take bytes: {sent:?}"),
    );
}

async fn receive(stream: &mut dyn Stream, length: usize) -> Vec<u8> {
    let mut bytes = vec![0; length];
    let read = within("receiving through the lane", stream.read_exact(&mut bytes)).await;
    check(
        read.is_ok(),
        &format!("the connection of the lane does not give back what was sent: {read:?}"),
    );
    bytes
}

async fn round_trip(stream: &mut dyn Stream, bytes: &[u8]) {
    send(&mut *stream, bytes).await;
    let back = receive(stream, bytes.len()).await;
    check(
        back == bytes,
        "the bytes that came back are not the bytes that were sent",
    );
}

/// After a short wait, exactly `wanted` connections have reached the server.
async fn only(echo: &Echo, wanted: usize) {
    sleep(SETTLE).await;
    let arrived = echo.accepted();
    check(
        arrived == wanted,
        &format!("{arrived} connections reached the server, but the lane was asked for {wanted}"),
    );
}

/// A local port where nobody listens.
async fn closed_port() -> u16 {
    let listener = TcpListener::bind(SocketAddr::new(LOOPBACK, 0))
        .await
        .expect("bind a local port");
    listener.local_addr().expect("the local port").port()
}

/// A server of the suite: it gives back what it gets and counts the connections that arrive.
struct Echo {
    port: u16,
    accepted: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

impl Echo {
    async fn start(address: IpAddr) -> Self {
        let listener = TcpListener::bind(SocketAddr::new(address, 0))
            .await
            .expect("bind the server of the suite");
        let port = listener
            .local_addr()
            .expect("the port of the server")
            .port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let task = tokio::spawn(accept(listener, Arc::clone(&accepted)));
        Self {
            port,
            accepted,
            task,
        }
    }

    fn at(&self, host: &str) -> Endpoint {
        Endpoint {
            host: host.to_owned(),
            port: self.port,
        }
    }

    fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }
}

impl Drop for Echo {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn accept(listener: TcpListener, accepted: Arc<AtomicUsize>) {
    loop {
        let (stream, _) = listener.accept().await.expect("accept a connection");
        accepted.fetch_add(1, Ordering::SeqCst);
        tokio::spawn(echo(stream));
    }
}

async fn echo(mut stream: TcpStream) {
    let (mut read, mut write) = stream.split();
    let _ = tokio::io::copy(&mut read, &mut write).await;
}
