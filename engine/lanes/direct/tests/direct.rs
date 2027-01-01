//! Tests of the direct lane. The checks of `lane_suite` (later ticket E0.3.9) are the first
//! group; they move into the shared suite when it lands.
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};
use xd_core::lane::{Endpoint, Lane, LaneError};
use xd_lane_direct::DirectLane;

const KILOBYTE: usize = 1024;

/// An echo server that counts the connections it accepts.
struct Server {
    port: u16,
    accepted: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

async fn echo_server(address: IpAddr) -> Server {
    let listener = TcpListener::bind(SocketAddr::new(address, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&accepted);
    let task = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            counter.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut bytes = vec![0; KILOBYTE];
                stream.read_exact(&mut bytes).await.unwrap();
                stream.write_all(&bytes).await.unwrap();
            });
        }
    });
    Server {
        port,
        accepted,
        task,
    }
}

fn endpoint(address: IpAddr, port: u16) -> Endpoint {
    Endpoint {
        host: address.to_string(),
        port,
    }
}

async fn send_and_receive_one_kilobyte(lane: &dyn Lane, to: &Endpoint) {
    let mut stream = lane.connect(to).await.unwrap();
    let sent = vec![7_u8; KILOBYTE];
    stream.write_all(&sent).await.unwrap();
    let mut received = vec![0_u8; KILOBYTE];
    stream.read_exact(&mut received).await.unwrap();
    assert_eq!(received, sent);
}

// Same cases as the shared lane suite (AC2).

#[test]
fn the_id_is_direct_and_the_system_chooses_the_card_ac3() {
    assert_eq!(DirectLane.id(), "direct");
    let binding = DirectLane
        .binding()
        .expect("a source with own sockets may use it");
    assert!(binding.device.is_none());
    assert!(binding.address.is_none());
}

#[tokio::test]
async fn a_number_is_looked_up_as_itself() {
    let answer = DirectLane.lookup("127.0.0.1").await.unwrap();
    assert_eq!(answer, Some(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]));
}

#[tokio::test]
async fn a_name_that_cannot_exist_is_unreachable() {
    let answer = DirectLane.lookup("not a host name").await;
    assert_eq!(answer.err(), Some(LaneError::Unreachable));
}

#[tokio::test]
async fn a_name_is_not_a_connect_target() {
    let to = Endpoint {
        host: "localhost".to_owned(),
        port: 80,
    };
    assert_eq!(
        DirectLane.connect(&to).await.err(),
        Some(LaneError::Unreachable)
    );
}

#[tokio::test]
async fn a_closed_port_is_refused() {
    let closed = echo_server(IpAddr::V4(Ipv4Addr::LOCALHOST)).await;
    let port = closed.port;
    closed.task.abort();
    let _ = closed.task.await;
    let answer = DirectLane
        .connect(&endpoint(IpAddr::V4(Ipv4Addr::LOCALHOST), port))
        .await;
    assert_eq!(answer.err(), Some(LaneError::Refused));
}

#[tokio::test]
async fn a_stream_sends_and_receives() {
    let server = echo_server(IpAddr::V4(Ipv4Addr::LOCALHOST)).await;
    send_and_receive_one_kilobyte(
        &DirectLane,
        &endpoint(IpAddr::V4(Ipv4Addr::LOCALHOST), server.port),
    )
    .await;
}

// AC1

#[tokio::test]
async fn lookup_returns_every_answer_of_the_system_and_connect_opens_one_connection() {
    let expected: Vec<IpAddr> = ("localhost", 0)
        .to_socket_addrs()
        .unwrap()
        .map(|answer| answer.ip())
        .collect();
    let answers = DirectLane.lookup("localhost").await.unwrap().unwrap();
    assert_eq!(answers, expected);
    let first = answers[0];
    let server = echo_server(first).await;
    send_and_receive_one_kilobyte(&DirectLane, &endpoint(first, server.port)).await;
    assert_eq!(server.accepted.load(Ordering::SeqCst), 1);
}

// AC3

// The paused clock jumps to the lane's own limit when the connect stays silent, so the ten seconds
// are measured on the controlled clock, not on the machine.
#[tokio::test(start_paused = true)]
async fn a_silent_address_is_unreachable_within_ten_seconds() {
    let started = tokio::time::Instant::now();
    let to = Endpoint {
        host: "192.0.2.1".to_owned(),
        port: 9,
    };
    let answer = DirectLane.connect(&to).await;
    assert_eq!(answer.err(), Some(LaneError::Unreachable));
    assert!(started.elapsed() <= Duration::from_secs(10) + Duration::from_millis(500));
}
