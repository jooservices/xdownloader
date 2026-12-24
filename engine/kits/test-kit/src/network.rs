//! Simulates a slow, delayed, cut or silent network around any lane.
//!
//! Each connection gets its own [`Shape`], in the order the connections are opened;
//! when there are more connections than shapes the last shape repeats. Time is the
//! clock of tokio, so a test with a paused clock takes milliseconds.

use std::io;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::{Instant, Sleep, sleep, sleep_until};
use xd_core::lane::{Binding, Endpoint, Lane, LaneError, Stream};

const NANOS_PER_SECOND: u128 = 1_000_000_000;

/// How one connection behaves. `None` and zero mean "no effect".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    /// Data rate of reads, in bytes per second.
    pub bytes_per_sec: Option<u64>,
    /// Time that passes before the connection opens.
    pub delay: Duration,
    /// After this many bytes a read fails with `ConnectionReset`.
    pub cut_after: Option<u64>,
    /// After this many bytes a read never answers and the connection stays open.
    pub silent_after: Option<u64>,
}

/// A lane that opens a plain TCP connection to the endpoint it is given.
pub struct TcpLane;

#[async_trait]
impl Lane for TcpLane {
    fn id(&self) -> &str {
        "tcp"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        let stream = TcpStream::connect((to.host.as_str(), to.port))
            .await
            .map_err(|_| LaneError::Refused)?;
        Ok(Box::new(stream))
    }
}

/// A lane that shapes every connection of the lane it wraps.
pub struct ShapedLane {
    inner: Arc<dyn Lane>,
    shapes: Vec<Shape>,
    opened: AtomicUsize,
}

impl ShapedLane {
    /// Wraps `inner`. No shapes: connections are not changed.
    pub fn new(inner: Arc<dyn Lane>, shapes: Vec<Shape>) -> Self {
        Self {
            inner,
            shapes,
            opened: AtomicUsize::new(0),
        }
    }

    fn next_shape(&self) -> Shape {
        let n = self.opened.fetch_add(1, Ordering::SeqCst);
        let last = self.shapes.len().saturating_sub(1);
        self.shapes.get(n.min(last)).cloned().unwrap_or_default()
    }
}

#[async_trait]
impl Lane for ShapedLane {
    fn id(&self) -> &str {
        self.inner.id()
    }

    async fn lookup(&self, host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        self.inner.lookup(host).await
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        let shape = self.next_shape();
        sleep(shape.delay).await;
        let inner = self.inner.connect(to).await?;
        Ok(Box::new(ShapedStream {
            inner,
            shape,
            count: 0,
            started: None,
            wait: None,
        }))
    }

    fn binding(&self) -> Option<Binding> {
        self.inner.binding()
    }
}

struct ShapedStream {
    inner: Box<dyn Stream>,
    shape: Shape,
    count: u64,
    started: Option<Instant>,
    wait: Option<Pin<Box<Sleep>>>,
}

/// What a read may do next.
enum Gate {
    Cut,
    Silent,
    Room(u64),
}

impl ShapedStream {
    fn gate(&self) -> Gate {
        let left = |limit: Option<u64>| limit.map_or(u64::MAX, |l| l.saturating_sub(self.count));
        let (cut, silent) = (left(self.shape.cut_after), left(self.shape.silent_after));
        match (cut, silent) {
            (0, _) => Gate::Cut,
            (_, 0) => Gate::Silent,
            (c, s) => Gate::Room(c.min(s)),
        }
    }

    /// Counts what was read and sets the time the next read has to wait for.
    fn account(&mut self, got: u64) {
        self.count += got;
        let Some(rate) = self.shape.bytes_per_sec else {
            return;
        };
        let start = *self.started.get_or_insert_with(Instant::now);
        let nanos = u128::from(self.count) * NANOS_PER_SECOND / u128::from(rate.max(1));
        let due = start + Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX));
        self.wait = Some(Box::pin(sleep_until(due)));
    }
}

impl AsyncRead for ShapedStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if let Some(wait) = this.wait.as_mut() {
            ready!(wait.as_mut().poll(cx));
            this.wait = None;
        }
        let room = match this.gate() {
            Gate::Cut => return Poll::Ready(Err(io::ErrorKind::ConnectionReset.into())),
            Gate::Silent => return Poll::Pending,
            Gate::Room(room) => room,
        };
        let take = usize::try_from(room)
            .unwrap_or(usize::MAX)
            .min(buf.remaining());
        let mut part = ReadBuf::new(buf.initialize_unfilled_to(take));
        ready!(Pin::new(&mut this.inner).poll_read(cx, &mut part))?;
        let got = part.filled().len();
        buf.advance(got);
        this.account(got as u64);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for ShapedStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, data)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}
