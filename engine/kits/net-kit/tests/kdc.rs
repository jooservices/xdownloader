//! One framed message to a KDC through the lane (XDWL-202).
use async_trait::async_trait;
use std::{
    net::IpAddr,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use xd_core::{
    lane::{Endpoint, Lane, LaneError, Stream},
    source::SourceError,
};
use xd_net_kit::exchange;

/// A lane that sends every name to one local port, and keeps the endpoints it was asked for.
struct Mapped {
    port: u16,
    asked: Mutex<Vec<Endpoint>>,
}

#[async_trait]
impl Lane for Mapped {
    fn id(&self) -> &str {
        "mapped"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        self.asked.lock().unwrap().push(to.clone());
        let stream = TcpStream::connect(("127.0.0.1", self.port))
            .await
            .map_err(|_| LaneError::Refused)?;
        Ok(Box::new(stream))
    }
}

/// A lane with a fixed refusal.
struct Failing(fn() -> LaneError);

#[async_trait]
impl Lane for Failing {
    fn id(&self) -> &str {
        "failing"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err((self.0)())
    }
}

fn kdc() -> Endpoint {
    Endpoint {
        host: "dc.xdl.test".to_owned(),
        port: 88,
    }
}

/// A KDC that reads one frame and writes `answer` (may be empty) before it closes.
async fn fixture(answer: Vec<u8>) -> (Arc<Mapped>, Arc<Mutex<Vec<Vec<u8>>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let lane = Arc::new(Mapped {
        port: listener.local_addr().unwrap().port(),
        asked: Mutex::new(Vec::new()),
    });
    let received = Arc::new(Mutex::new(Vec::new()));
    let keep = Arc::clone(&received);
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut length = [0_u8; 4];
        stream.read_exact(&mut length).await.unwrap();
        let mut body = vec![0_u8; u32::from_be_bytes(length) as usize];
        stream.read_exact(&mut body).await.unwrap();
        keep.lock().unwrap().push([length.to_vec(), body].concat());
        stream.write_all(&answer).await.unwrap();
    });
    (lane, received)
}

fn frame(body: &[u8]) -> Vec<u8> {
    let mut framed = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
    framed.extend_from_slice(body);
    framed
}

fn is_transient(error: &SourceError) -> bool {
    matches!(error, SourceError::Transient { .. })
}

#[tokio::test]
async fn a_frame_gets_the_frame_of_the_answer_through_the_lane_given_ac1() {
    let answer = frame(b"the answer of the kdc");
    let (lane, received) = fixture(answer.clone()).await;
    let sent = frame(b"the message");
    assert_eq!(exchange(&*lane, &kdc(), &sent).await.unwrap(), answer);
    assert_eq!(*received.lock().unwrap(), vec![sent]);
    assert_eq!(*lane.asked.lock().unwrap(), vec![kdc()]);
}

#[tokio::test]
async fn an_answer_of_the_size_limit_is_read_and_an_empty_one_too() {
    for size in [0, 1 << 20] {
        let answer = frame(&vec![7_u8; size]);
        let (lane, _) = fixture(answer.clone()).await;
        assert_eq!(
            exchange(&*lane, &kdc(), &frame(b"x")).await.unwrap(),
            answer
        );
    }
}

#[tokio::test]
async fn a_short_frame_a_frame_above_one_mebibyte_and_no_answer_are_transient_ac1() {
    let mut short = frame(b"0123456789");
    short.truncate(8);
    let too_long = frame(&vec![0_u8; (1 << 20) + 1]);
    for answer in [short, too_long, vec![0, 0], Vec::new()] {
        let (lane, _) = fixture(answer).await;
        let error = exchange(&*lane, &kdc(), &frame(b"x")).await.unwrap_err();
        assert!(is_transient(&error), "{error:?}");
    }
}

#[tokio::test]
async fn a_kdc_that_cannot_be_reached_is_transient_and_another_refusal_is_not() {
    for lane_error in [|| LaneError::Unreachable, || LaneError::Refused] {
        let error = exchange(&Failing(lane_error), &kdc(), &frame(b"x"))
            .await
            .unwrap_err();
        assert!(is_transient(&error), "{error:?}");
    }
    match exchange(&Failing(|| LaneError::QuotaUsed), &kdc(), &frame(b"x")).await {
        Err(SourceError::Permanent(failure)) => assert_eq!(failure.code, "lane.quota_used"),
        other => panic!("{other:?}"),
    }
}
