//! `xdl watch`: the events of the engine, as they happen, until Ctrl-C.
use std::future::Future;
use std::io::Write;
use std::pin::{Pin, pin};

use bytes::Bytes;
use clap::{Arg, Command};
use http_body_util::BodyExt;
use hyper::body::Body;

use super::downloads::encoded;
#[cfg(test)]
use super::{coverage::CommandInfo, table::Op};
use crate::client::{CliError, Client};

/// `xdl watch [--kinds A,B] [--after ID]`
pub fn command() -> Command {
    Command::new("watch")
        .about("Print the events of the engine as they happen; Ctrl-C ends it")
        .arg(
            Arg::new("kinds")
                .long("kinds")
                .value_name("KINDS")
                .help("Only these kinds of events, separated by commas"),
        )
        .arg(
            Arg::new("after")
                .long("after")
                .value_name("ID")
                .help("Go on after the event with this id"),
        )
}

/// The path of the stream, with the kinds that are wanted.
fn path(kinds: Option<&str>) -> String {
    kinds.map_or_else(
        || "/events".to_owned(),
        |kinds| format!("/events?kinds={}", encoded(kinds)),
    )
}

/// Writes every chunk of the stream as it comes, until the stream ends or `stop` is ready.
async fn copy<B, S>(
    mut body: B,
    stop: &mut Pin<&mut S>,
    out: &mut dyn Write,
) -> Result<(), CliError>
where
    B: Body<Data = Bytes> + Unpin,
    S: Future<Output = std::io::Result<()>>,
{
    loop {
        let frame = tokio::select! {
            biased;
            _ = stop.as_mut() => return Ok(()),
            frame = body.frame() => frame,
        };
        match frame {
            None => return Ok(()),
            Some(Err(_)) => return Err(CliError::NoEngine("the stream broke".to_owned())),
            Some(Ok(frame)) => {
                let data = frame.into_data().unwrap_or_default();
                let _ = out.write_all(&data);
                let _ = out.flush();
            }
        }
    }
}

/// Prints the events until the engine ends the stream or the user presses Ctrl-C.
///
/// # Errors
/// What the engine refused (`events.expired` for an old id), or a stream that broke.
pub async fn run(
    client: &Client,
    (kinds, after): (Option<String>, Option<String>),
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let headers: Vec<_> = after.into_iter().map(|id| ("Last-Event-ID", id)).collect();
    let mut stop = pin!(tokio::signal::ctrl_c());
    let body = client.stream(&path(kinds.as_deref()), &headers).await?;
    copy(body, &mut stop, out).await
}

#[cfg(test)]
const EVENTS: Op = ("GET", "/events");

/// The operations that `xdl watch` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "watch",
    operations: &[EVENTS],
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::task::{Context, Poll};

    use http_body_util::Full;
    use hyper::body::Frame;

    /// A body that gives these frames, then ends.
    struct Script(VecDeque<std::io::Result<Frame<Bytes>>>);

    impl Body for Script {
        type Data = Bytes;
        type Error = std::io::Error;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<std::io::Result<Frame<Bytes>>>> {
            Poll::Ready(self.0.pop_front())
        }
    }

    fn data(text: &str) -> std::io::Result<Frame<Bytes>> {
        Ok(Frame::data(Bytes::from(text.to_owned())))
    }

    async fn written<B>(body: B, stop: bool) -> (Result<(), CliError>, String)
    where
        B: Body<Data = Bytes> + Unpin,
    {
        let mut out = Vec::new();
        let result = if stop {
            let mut stop = pin!(std::future::ready(Ok(())));
            copy(body, &mut stop, &mut out).await
        } else {
            let mut stop = pin!(std::future::pending());
            copy(body, &mut stop, &mut out).await
        };
        (result, String::from_utf8(out).unwrap())
    }

    #[tokio::test]
    async fn the_chunks_are_written_as_they_come_and_trailers_are_skipped() {
        let script = Script(VecDeque::from([
            data("id: 1\n"),
            Ok(Frame::trailers(hyper::HeaderMap::new())),
            data("id: 2\n"),
        ]));
        let (result, text) = written(script, false).await;
        assert!(result.is_ok());
        assert_eq!(text, "id: 1\nid: 2\n");
        let (result, text) = written(Full::new(Bytes::from("x")), false).await;
        assert!(result.is_ok());
        assert_eq!(text, "x");
    }

    #[tokio::test]
    async fn a_broken_stream_is_an_error_of_the_engine() {
        let broken = Script(VecDeque::from([Err(std::io::ErrorKind::BrokenPipe.into())]));
        let (result, text) = written(broken, false).await;
        assert!(matches!(result, Err(CliError::NoEngine(_))));
        assert_eq!(text, "");
    }

    #[tokio::test]
    async fn ctrl_c_ends_the_watch_without_an_error() {
        let (result, text) = written(Full::new(Bytes::from("x")), true).await;
        assert!(result.is_ok());
        assert_eq!(text, "");
    }

    #[test]
    fn the_kinds_are_asked_for_when_they_are_given() {
        assert_eq!(path(None), "/events");
        assert_eq!(path(Some("a,b")), "/events?kinds=a%2Cb");
    }
}
