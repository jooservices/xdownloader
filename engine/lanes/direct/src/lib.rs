//! The normal way through the network: it uses whatever the system uses.
use async_trait::async_trait;
use std::{
    io::{self, ErrorKind},
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use tokio::{
    net::{TcpStream, lookup_host},
    time::{error::Elapsed, timeout},
};
use xd_core::lane::{Binding, Endpoint, Lane, LaneError, Stream};

/// The longest a connection may take to open.
const CONNECT_LIMIT: Duration = Duration::from_secs(10);

/// The normal lane, using the system network.
pub struct DirectLane;

/// Turns the end of a timed attempt into the answer of the lane.
fn lane_result<T>(outcome: Result<io::Result<T>, Elapsed>) -> Result<T, LaneError> {
    match outcome {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) if error.kind() == ErrorKind::ConnectionRefused => Err(LaneError::Refused),
        Ok(Err(_)) | Err(_) => Err(LaneError::Unreachable),
    }
}

#[async_trait]
impl Lane for DirectLane {
    fn id(&self) -> &str {
        "direct"
    }

    async fn lookup(&self, host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        let answers = lookup_host((host, 0))
            .await
            .map_err(|_| LaneError::Unreachable)?;
        Ok(Some(answers.map(|answer| answer.ip()).collect()))
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        let address = to
            .host
            .parse::<IpAddr>()
            .map_err(|_| LaneError::Unreachable)?;
        let target = SocketAddr::new(address, to.port);
        let stream = lane_result(timeout(CONNECT_LIMIT, TcpStream::connect(target)).await)?;
        Ok(Box::new(stream))
    }

    /// No card is chosen: the system decides, so a source with own sockets may use this lane.
    fn binding(&self) -> Option<Binding> {
        Some(Binding {
            device: None,
            address: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Elapsed, ErrorKind, LaneError, io, lane_result, timeout};
    use std::{future::pending, time::Duration};

    async fn elapsed() -> Elapsed {
        timeout(Duration::from_millis(1), pending::<io::Result<()>>())
            .await
            .unwrap_err()
    }

    #[test]
    fn a_connection_is_passed_on() {
        assert_eq!(lane_result(Ok(Ok(5))), Ok(5));
    }

    #[test]
    fn a_refusal_is_refused() {
        let outcome: Result<io::Result<()>, Elapsed> = Ok(Err(ErrorKind::ConnectionRefused.into()));
        assert_eq!(lane_result(outcome), Err(LaneError::Refused));
    }

    #[test]
    fn any_other_error_is_unreachable() {
        let outcome: Result<io::Result<()>, Elapsed> = Ok(Err(ErrorKind::TimedOut.into()));
        assert_eq!(lane_result(outcome), Err(LaneError::Unreachable));
    }

    #[tokio::test(start_paused = true)]
    async fn the_end_of_the_time_is_unreachable() {
        let outcome: Result<io::Result<()>, Elapsed> = Err(elapsed().await);
        assert_eq!(lane_result(outcome), Err(LaneError::Unreachable));
    }
}
