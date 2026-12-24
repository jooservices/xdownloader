use std::io;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::time::Instant;
use xd_core::lane::{Binding, Endpoint, Lane, LaneError, Stream};
use xd_test_kit::{FakeServer, Shape, ShapedLane, TcpLane};

/// A stream whose reads fail with a timeout.
struct Broken;

impl AsyncRead for Broken {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }
}

impl AsyncWrite for Broken {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(Ok(data.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// A lane whose connections hold `size` bytes and then end.
struct Source {
    size: usize,
    refuse: bool,
    broken: bool,
}

#[async_trait]
impl Lane for Source {
    fn id(&self) -> &str {
        "source"
    }
    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }
    async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        if self.refuse {
            return Err(LaneError::Refused);
        }
        if self.broken {
            return Ok(Box::new(Broken));
        }
        let (mut far, near) = tokio::io::duplex(self.size.max(1));
        let size = self.size;
        tokio::spawn(async move {
            far.write_all(&vec![7u8; size]).await.expect("fill");
            far.shutdown().await.expect("end");
            let mut sink = Vec::new();
            far.read_to_end(&mut sink).await.expect("drain");
        });
        Ok(Box::new(near))
    }
    fn binding(&self) -> Option<Binding> {
        Some(Binding {
            device: Some("eth9".into()),
            address: None,
        })
    }
}

fn endpoint() -> Endpoint {
    Endpoint {
        host: "example.test".into(),
        port: 80,
    }
}

fn lane(size: usize, shapes: Vec<Shape>) -> ShapedLane {
    ShapedLane::new(
        Arc::new(Source {
            size,
            refuse: false,
            broken: false,
        }),
        shapes,
    )
}

fn rate(bytes_per_sec: u64) -> Shape {
    Shape {
        bytes_per_sec: Some(bytes_per_sec),
        ..Shape::default()
    }
}

async fn read_all(stream: &mut Box<dyn Stream>) -> (usize, io::Result<()>) {
    let mut got = 0;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match stream.read(&mut buf).await {
            Ok(0) => return (got, Ok(())),
            Ok(n) => got += n,
            Err(e) => return (got, Err(e)),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn ac1_one_megabyte_per_second_takes_five_seconds() {
    let l = lane(5_000_000, vec![rate(1_000_000)]);
    let mut s = l.connect(&endpoint()).await.expect("connect");
    let start = Instant::now();
    let (got, end) = read_all(&mut s).await;
    let took = start.elapsed().as_secs_f64();
    assert_eq!((got, end.is_ok()), (5_000_000, true));
    assert!((4.75..=5.25).contains(&took), "took {took}");
}

#[tokio::test(start_paused = true)]
async fn ac2_cut_after_three_megabytes_gives_them_then_an_error() {
    let shape = Shape {
        cut_after: Some(3_000_000),
        ..Shape::default()
    };
    let l = lane(5_000_000, vec![shape]);
    let mut s = l.connect(&endpoint()).await.expect("connect");
    let (got, end) = read_all(&mut s).await;
    assert_eq!(got, 3_000_000);
    assert_eq!(end.expect_err("cut").kind(), io::ErrorKind::ConnectionReset);
    let mut one = [0u8; 1];
    assert!(s.read(&mut one).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn ac3_one_slow_connection_does_not_slow_the_others() {
    let mut shapes = vec![Shape::default(); 8];
    shapes[2] = rate(10_000);
    let l = lane(100_000, shapes);
    let mut streams = Vec::new();
    for _ in 0..8 {
        streams.push(l.connect(&endpoint()).await.expect("connect"));
    }
    let start = Instant::now();
    let mut times = Vec::new();
    for mut s in streams {
        times.push(tokio::spawn(async move {
            let (got, _) = read_all(&mut s).await;
            (got, start.elapsed())
        }));
    }
    for (i, t) in times.into_iter().enumerate() {
        let (got, took) = t.await.expect("join");
        assert_eq!(got, 100_000);
        if i == 2 {
            assert!(took >= Duration::from_secs(9), "slow took {took:?}");
        } else {
            assert_eq!(took, Duration::ZERO, "connection {i}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_last_shape_repeats_for_more_connections() {
    let l = lane(10_000, vec![Shape::default(), rate(1_000)]);
    let start = Instant::now();
    for expected in [0, 10, 10] {
        let mut s = l.connect(&endpoint()).await.expect("connect");
        let before = start.elapsed();
        assert!(read_all(&mut s).await.1.is_ok());
        let took = (start.elapsed() - before).as_secs();
        assert!(took.abs_diff(expected) <= 1, "{took} vs {expected}");
    }
}

#[tokio::test(start_paused = true)]
async fn no_shapes_means_no_shaping() {
    let l = lane(10_000, vec![]);
    let mut s = l.connect(&endpoint()).await.expect("connect");
    let start = Instant::now();
    assert_eq!(read_all(&mut s).await.0, 10_000);
    assert_eq!(start.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn delay_comes_before_the_connection_opens() {
    let shape = Shape {
        delay: Duration::from_secs(2),
        ..Shape::default()
    };
    let l = lane(10, vec![shape]);
    let start = Instant::now();
    l.connect(&endpoint()).await.expect("connect");
    assert_eq!(start.elapsed(), Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn silent_after_stops_all_data_without_closing() {
    let shape = Shape {
        silent_after: Some(1_000),
        ..Shape::default()
    };
    let l = lane(5_000, vec![shape]);
    let mut s = l.connect(&endpoint()).await.expect("connect");
    let mut buf = vec![0u8; 4_096];
    assert_eq!(s.read(&mut buf).await.expect("first"), 1_000);
    let more = tokio::time::timeout(Duration::from_secs(3600), s.read(&mut buf)).await;
    assert!(more.is_err(), "the stream must stay silent");
}

#[tokio::test(start_paused = true)]
async fn a_partial_read_waits_before_the_next_one() {
    let l = lane(4_000, vec![rate(1_000)]);
    let mut s = l.connect(&endpoint()).await.expect("connect");
    let mut buf = [0u8; 1_000];
    let start = Instant::now();
    s.read_exact(&mut buf).await.expect("one");
    s.read_exact(&mut buf).await.expect("two");
    assert_eq!(start.elapsed(), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn writes_go_through_untouched() {
    let l = lane(1, vec![rate(1)]);
    let mut s = l.connect(&endpoint()).await.expect("connect");
    let start = Instant::now();
    s.write_all(b"hello").await.expect("write");
    s.flush().await.expect("flush");
    s.shutdown().await.expect("shutdown");
    assert_eq!(start.elapsed(), Duration::ZERO);
}

#[tokio::test]
async fn id_lookup_binding_and_errors_come_from_the_inner_lane() {
    let l = lane(1, vec![]);
    assert_eq!(l.id(), "source");
    assert_eq!(l.lookup("x").await, Ok(None));
    assert_eq!(l.binding().and_then(|b| b.device).as_deref(), Some("eth9"));
    let bad = ShapedLane::new(
        Arc::new(Source {
            size: 1,
            refuse: true,
            broken: false,
        }),
        vec![],
    );
    assert!(matches!(
        bad.connect(&endpoint()).await,
        Err(LaneError::Refused)
    ));
}

#[tokio::test]
async fn an_error_of_the_inner_stream_reaches_the_reader() {
    let inner = Source {
        size: 1,
        refuse: false,
        broken: true,
    };
    let l = ShapedLane::new(Arc::new(inner), vec![rate(10)]);
    let mut s = l.connect(&endpoint()).await.expect("connect");
    let (got, end) = read_all(&mut s).await;
    assert_eq!(got, 0);
    assert_eq!(end.expect_err("inner").kind(), io::ErrorKind::TimedOut);
    s.write_all(b"x").await.expect("write");
    s.flush().await.expect("flush");
    s.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn the_tcp_lane_opens_a_connection_and_refuses_a_closed_port() {
    let server = FakeServer::start(1).await;
    let port = server.url.rsplit(':').next().unwrap().parse().unwrap();
    let lane = TcpLane;
    assert_eq!(lane.id(), "tcp");
    assert_eq!(lane.lookup("localhost").await.unwrap(), None);
    let open = Endpoint {
        host: "127.0.0.1".into(),
        port,
    };
    assert!(lane.connect(&open).await.is_ok());
    let closed = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let shut = Endpoint {
        host: "127.0.0.1".into(),
        port,
    };
    assert!(matches!(
        lane.connect(&shut).await.err(),
        Some(LaneError::Refused)
    ));
}
