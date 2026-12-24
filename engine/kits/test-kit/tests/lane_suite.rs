//! Tests of the shared Lane suite: a small correct lane, and the same lane made wrong in one way at a time.

use std::future::{Future, pending};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::panic::{AssertUnwindSafe, panic_any};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::FutureExt;
use tokio::net::{TcpStream, lookup_host};
use tokio::time::{sleep, timeout};
use xd_core::lane::{Endpoint, Lane, LaneError, Stream};
use xd_test_kit::lane_suite;

/// The host the suite uses as one that does not answer.
const SILENT: &str = "192.0.2.1";
/// What the sample lane waits for a connection: Windows refuses a closed local port only after about two seconds; the suite allows ten.
const PATIENCE: Duration = Duration::from_secs(5);

/// The one way in which the sample lane is wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flaw {
    /// Not wrong.
    None,
    /// Opens a second direct connection next to every connection it gives out.
    SecondConnection,
    /// Never connects.
    NeverConnects,
    /// Never answers a connection at all.
    Hangs,
    /// Says "unreachable" for a closed port.
    RefusalIsUnreachable,
    /// Says "refused" for a host that does not answer.
    SilenceIsRefused,
    /// Waits eleven seconds for a host that does not answer.
    SilenceTakesTooLong,
    /// Cannot look any name up.
    LookupFails,
    /// Answers every name with an address that is not a local one.
    LookupAnswersFar,
    /// Answers every name with no address.
    LookupAnswersNothing,
    /// Leaves the lookup to the other end, as a proxy does. This is correct.
    LookupIsRemote,
    /// Refuses a second connection.
    OneConnectionOnly,
    /// Panics with a fixed text.
    PanicsWithText,
    /// Panics with something that is not text.
    PanicsWithoutText,
}

struct Sample {
    flaw: Flaw,
    asked: Mutex<usize>,
    kept: Mutex<Vec<TcpStream>>,
}

impl Sample {
    fn new(flaw: Flaw) -> Self {
        Self {
            flaw,
            asked: Mutex::new(0),
            kept: Mutex::new(Vec::new()),
        }
    }

    /// The address to connect to: the host as it is, or the first IPv4 answer of the system.
    async fn address(to: &Endpoint) -> Result<SocketAddr, LaneError> {
        if let Ok(ip) = to.host.parse::<IpAddr>() {
            return Ok(SocketAddr::new(ip, to.port));
        }
        let mut answers = lookup_host((to.host.as_str(), to.port))
            .await
            .map_err(|_| LaneError::Unreachable)?;
        answers
            .find(SocketAddr::is_ipv4)
            .ok_or(LaneError::Unreachable)
    }

    /// The faults that show before any connection is tried.
    async fn refuse_early(&self, to: &Endpoint) -> Result<(), LaneError> {
        let before = std::mem::replace(&mut *self.asked.lock().unwrap(), 1);
        let silent = to.host == SILENT;
        match self.flaw {
            Flaw::NeverConnects => Err(LaneError::Unreachable),
            Flaw::Hangs => pending().await,
            Flaw::PanicsWithText => panic!("the lane broke"),
            Flaw::PanicsWithoutText => panic_any(7_u8),
            Flaw::OneConnectionOnly if before > 0 => Err(LaneError::Refused),
            Flaw::SilenceIsRefused if silent => Err(LaneError::Refused),
            Flaw::SilenceTakesTooLong if silent => {
                sleep(Duration::from_secs(11)).await;
                Err(LaneError::Unreachable)
            }
            _ => Ok(()),
        }
    }

    fn failure(&self, kind: ErrorKind) -> LaneError {
        match (kind, self.flaw) {
            (ErrorKind::ConnectionRefused, Flaw::RefusalIsUnreachable) => LaneError::Unreachable,
            (ErrorKind::ConnectionRefused, _) => LaneError::Refused,
            _ => LaneError::Unreachable,
        }
    }
}

#[async_trait]
impl Lane for Sample {
    fn id(&self) -> &str {
        "sample"
    }

    async fn lookup(&self, host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        match self.flaw {
            Flaw::LookupFails => Err(LaneError::Unreachable),
            Flaw::LookupAnswersFar => Ok(Some(vec![IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9))])),
            Flaw::LookupAnswersNothing => Ok(Some(Vec::new())),
            Flaw::LookupIsRemote => Ok(None),
            _ => {
                let answers = lookup_host((host, 0))
                    .await
                    .map_err(|_| LaneError::Unreachable)?;
                Ok(Some(answers.map(|answer| answer.ip()).collect()))
            }
        }
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        self.refuse_early(to).await?;
        let address = Self::address(to).await?;
        let patience = if to.host == SILENT {
            PATIENCE
        } else {
            Duration::MAX
        };
        let stream = match timeout(patience, TcpStream::connect(address)).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => return Err(self.failure(error.kind())),
            Err(_) => return Err(LaneError::Unreachable),
        };
        if self.flaw == Flaw::SecondConnection {
            let second = TcpStream::connect(address)
                .await
                .expect("a second connection");
            self.kept.lock().unwrap().push(second);
        }
        Ok(Box::new(stream))
    }
}

async fn run(flaw: Flaw) {
    lane_suite(move || Arc::new(Sample::new(flaw))).await;
}

/// The text of the panic of a suite that must fail.
async fn panic_text(suite: impl Future<Output = ()>) -> String {
    let payload = AssertUnwindSafe(suite)
        .catch_unwind()
        .await
        .expect_err("the suite must fail");
    let text = payload.downcast_ref::<String>().cloned();
    text.unwrap_or_else(|| "a panic that is not text".to_owned())
}

#[tokio::test]
async fn test_a_correct_lane_passes() {
    run(Flaw::None).await;
}

#[tokio::test]
async fn test_a_lane_that_leaves_the_lookup_to_the_other_end_passes() {
    run(Flaw::LookupIsRemote).await;
}

#[tokio::test]
async fn a_lane_that_opens_a_second_direct_connection_fails_ac3() {
    let text = panic_text(run(Flaw::SecondConnection)).await;
    assert!(
        text.contains("connects") || text.contains("name_is_looked_up_through_the_lane"),
        "{text}"
    );
}

#[tokio::test]
#[should_panic(expected = "connects: ")]
async fn test_a_lane_that_cannot_connect_fails_connects() {
    run(Flaw::NeverConnects).await;
}

#[tokio::test]
#[should_panic(expected = "refused_is_refused: ")]
async fn test_a_lane_that_calls_a_refusal_unreachable_fails_refused_is_refused() {
    run(Flaw::RefusalIsUnreachable).await;
}

#[tokio::test]
#[should_panic(expected = "silent_host_is_unreachable_within_10_s: ")]
async fn test_a_lane_that_calls_silence_a_refusal_fails_silent_host() {
    run(Flaw::SilenceIsRefused).await;
}

// The real clock: Windows refuses a closed local port after about two real seconds, which a paused clock would skip.
#[tokio::test]
#[should_panic(expected = "silent_host_is_unreachable_within_10_s: ")]
async fn test_a_lane_that_waits_eleven_seconds_fails_silent_host() {
    run(Flaw::SilenceTakesTooLong).await;
}

#[tokio::test]
#[should_panic(expected = "name_is_looked_up_through_the_lane: ")]
async fn test_a_lane_that_cannot_look_a_name_up_fails_the_lookup() {
    run(Flaw::LookupFails).await;
}

#[tokio::test]
#[should_panic(expected = "name_is_looked_up_through_the_lane: ")]
async fn test_a_lane_that_answers_a_far_address_for_localhost_fails_the_lookup() {
    run(Flaw::LookupAnswersFar).await;
}

#[tokio::test]
#[should_panic(expected = "name_is_looked_up_through_the_lane: ")]
async fn test_a_lane_that_answers_no_address_for_localhost_fails_the_lookup() {
    run(Flaw::LookupAnswersNothing).await;
}

#[tokio::test]
#[should_panic(expected = "two_connections_do_not_disturb: ")]
async fn test_a_lane_that_refuses_a_second_connection_fails_two_connections() {
    run(Flaw::OneConnectionOnly).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "connects: connecting")]
async fn test_a_lane_that_never_answers_fails_by_the_name_of_the_case() {
    run(Flaw::Hangs).await;
}

#[tokio::test]
#[should_panic(expected = "connects: the lane broke")]
async fn test_a_panic_with_a_fixed_text_inside_a_lane_is_named_by_the_case() {
    run(Flaw::PanicsWithText).await;
}

#[tokio::test]
#[should_panic(expected = "connects: a panic that is not text")]
async fn test_a_panic_without_text_inside_a_lane_is_named_by_the_case() {
    run(Flaw::PanicsWithoutText).await;
}
