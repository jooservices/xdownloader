//! One session: the browser opens the host, says `Hello`, then calls and listens until it closes.
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinSet;

use crate::engine::{Call, Engine};
use crate::frame::{self, FROM_BROWSER_MAX, FrameError, TO_BROWSER_MAX};
use crate::message::{
    FromBrowser, HOST_BAD_MESSAGE, HOST_TOO_BIG, HOST_VERSION, ToBrowser, VERSION,
};

/// The text of a message to the browser; a reply that is too big becomes a `Fail`, an event that
/// is too big is dropped (`None`).
fn encode(message: &ToBrowser) -> Option<Vec<u8>> {
    let bytes = serde_json::to_vec(message).unwrap_or_default();
    if bytes.len() <= TO_BROWSER_MAX {
        return Some(bytes);
    }
    let ToBrowser::Reply { id, .. } = message else {
        return None;
    };
    serde_json::to_vec(&ToBrowser::fail(*id, HOST_TOO_BIG)).ok()
}

/// Writes every message of `inbox` until all senders are gone or the output breaks.
async fn write_all<W: AsyncWrite + Unpin>(mut output: W, mut inbox: UnboundedReceiver<ToBrowser>) {
    while let Some(message) = inbox.recv().await {
        let Some(bytes) = encode(&message) else {
            continue;
        };
        if frame::write(&mut output, &bytes, TO_BROWSER_MAX)
            .await
            .is_err()
        {
            return;
        }
    }
}

/// The first message must be `Hello` of this version; the answer says which engine is known.
fn greet(first: Option<Vec<u8>>, engine: &Engine) -> Result<ToBrowser, ToBrowser> {
    let hello = first.and_then(|bytes| serde_json::from_slice::<FromBrowser>(&bytes).ok());
    match hello {
        Some(FromBrowser::Hello { version: VERSION }) => Ok(ToBrowser::Hello {
            version: VERSION,
            engine: engine.version(),
            port: engine.port(),
        }),
        _ => Err(ToBrowser::fail(0, HOST_VERSION)),
    }
}

/// Starts what one message asks for, or says why it cannot.
fn dispatch(
    bytes: &[u8],
    engine: &Arc<Engine>,
    out: &UnboundedSender<ToBrowser>,
    tasks: &mut JoinSet<()>,
) {
    match serde_json::from_slice::<FromBrowser>(bytes) {
        Ok(FromBrowser::Call {
            id,
            method,
            path,
            headers,
            body,
        }) => {
            let (engine, out) = (Arc::clone(engine), out.clone());
            tasks.spawn(async move {
                let call = Call {
                    method: &method,
                    path: &path,
                    headers: &headers,
                    body: &body,
                };
                let _ = out.send(match engine.call(&call).await {
                    Ok((status, body)) => ToBrowser::Reply { id, status, body },
                    Err(failure) => ToBrowser::fail(id, failure.code()),
                });
            });
        }
        Ok(FromBrowser::Listen { kinds }) => {
            let (engine, out) = (Arc::clone(engine), out.clone());
            tasks.spawn(async move { engine.events(&kinds, &out).await });
        }
        Ok(FromBrowser::Hello { .. }) | Err(_) => {
            let _ = out.send(ToBrowser::fail(0, HOST_BAD_MESSAGE));
        }
    }
}

/// Runs a session until the browser closes `input`. Calls run side by side; the events of a
/// `Listen` are passed on while the session lasts.
///
/// # Errors
/// The error of the input: a message that is too big or a stream that broke. A session that ends
/// because the browser closed it is `Ok`.
pub async fn run<R, W>(mut input: R, output: W, engine: Engine) -> Result<(), FrameError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let engine = Arc::new(engine);
    let (out, inbox) = mpsc::unbounded_channel();
    let writer = tokio::spawn(write_all(output, inbox));
    let first = frame::read(&mut input, FROM_BROWSER_MAX).await;
    let greeting = greet(first.as_ref().ok().cloned().flatten(), &engine);
    let welcome = greeting.is_ok();
    let _ = out.send(greeting.unwrap_or_else(|refusal| refusal));
    let mut tasks = JoinSet::new();
    let mut ended = first.map(|_| ());
    while welcome && ended.is_ok() {
        match frame::read(&mut input, FROM_BROWSER_MAX).await {
            Ok(Some(bytes)) => dispatch(&bytes, &engine, &out, &mut tasks),
            Ok(None) => break,
            Err(error) => ended = Err(error),
        }
    }
    tasks.abort_all();
    drop(out);
    let _ = writer.await;
    ended
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use serde_json::json;
    use tokio::io::AsyncReadExt;

    use super::*;

    fn big(kind: &str) -> ToBrowser {
        let body = json!("x".repeat(TO_BROWSER_MAX));
        match kind {
            "reply" => ToBrowser::Reply {
                id: 4,
                status: 200,
                body,
            },
            _ => ToBrowser::Event { event: body },
        }
    }

    #[test]
    fn a_big_reply_becomes_a_failure_and_a_big_event_is_dropped() {
        let reply = encode(&big("reply")).unwrap();
        let read: ToBrowser = serde_json::from_slice(&reply).unwrap();
        assert_eq!(read, ToBrowser::fail(4, HOST_TOO_BIG));
        assert!(encode(&big("event")).is_none());
        assert!(encode(&ToBrowser::fail(1, "a.b")).is_some());
    }

    #[tokio::test]
    async fn a_dropped_message_does_not_stop_the_writer_and_a_broken_output_does() {
        let (out, inbox) = mpsc::unbounded_channel();
        out.send(big("event")).unwrap();
        out.send(ToBrowser::fail(2, "a.b")).unwrap();
        drop(out);
        let (output, mut seen) = tokio::io::duplex(4096);
        write_all(output, inbox).await;
        let mut bytes = Vec::new();
        seen.read_to_end(&mut bytes).await.unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("\"id\":2"));
        assert!(!text.contains("xxxx"));
        let (out, inbox) = mpsc::unbounded_channel();
        out.send(ToBrowser::fail(3, "a.b")).unwrap();
        let (closed, other) = tokio::io::duplex(1);
        drop(other);
        tokio::time::timeout(Duration::from_secs(5), write_all(closed, inbox))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_session_without_a_hello_ends_with_a_failure() {
        let engine = Engine::new(PathBuf::new(), PathBuf::new());
        let (output, mut seen) = tokio::io::duplex(4096);
        let done = run(tokio::io::empty(), output, engine).await;
        assert!(done.is_ok());
        let mut bytes = Vec::new();
        seen.read_to_end(&mut bytes).await.unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains(HOST_VERSION));
    }
}
