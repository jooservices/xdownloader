//! The Chrome DevTools Protocol over the socket of the browser: the only place of `tokio-tungstenite`.
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// The biggest message taken from the browser. A page could make the browser send more.
const MAX_MESSAGE: usize = 32 * 1024 * 1024;
/// The deepest nesting of brackets taken from the browser; below it a message is read without the
/// recursion limit of the JSON reader, so a hostile page cannot make a deep tree that breaks the stack.
const MAX_NESTING: usize = 1_500;

/// Something that the browser tells without being asked.
#[derive(Debug)]
pub(crate) struct Event {
    pub(crate) method: String,
    pub(crate) params: Value,
    /// The session of the page it belongs to; `None` for the browser itself.
    pub(crate) session: Option<String>,
}

/// Why a call has no answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CdpError {
    /// The socket is closed: the browser ended.
    Closed,
    /// The browser answered with an error, or without the field that was needed.
    Refused(String),
}

type Reply = Result<Value, CdpError>;
type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Reply>>>>;

/// A connection to the browser. It is closed when it is dropped.
pub(crate) struct Cdp {
    out: mpsc::UnboundedSender<String>,
    pending: Pending,
    next: AtomicU64,
    task: JoinHandle<()>,
}

impl Drop for Cdp {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Cdp {
    /// Connects to `url` (`ws://127.0.0.1:<port>/devtools/browser/<id>`); the events come on the
    /// second value.
    pub(crate) async fn connect(
        url: &str,
    ) -> Result<(Self, mpsc::UnboundedReceiver<Event>), CdpError> {
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let (socket, _) = connect_async_with_config(url, Some(config), false)
            .await
            .map_err(|_| CdpError::Closed)?;
        let (out, lines) = mpsc::unbounded_channel();
        let (events_tx, events) = mpsc::unbounded_channel();
        let pending = Pending::default();
        let task = tokio::spawn(pump(socket, lines, Arc::clone(&pending), events_tx));
        let cdp = Self {
            out,
            pending,
            next: AtomicU64::new(1),
            task,
        };
        Ok((cdp, events))
    }

    /// Calls `method` of the browser (`session` `None`) or of a page and waits for the answer.
    pub(crate) async fn call(&self, session: Option<&str>, method: &str, params: Value) -> Reply {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, tx);
        let mut message = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        if self.out.send(message.to_string()).is_err() {
            return Err(CdpError::Closed);
        }
        rx.await.unwrap_or(Err(CdpError::Closed))
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Owns the socket: sends what `call` asks and sorts what comes into answers and events. Ends when
/// the socket ends; the calls that wait then get [`CdpError::Closed`].
async fn pump(
    mut socket: Socket,
    mut lines: mpsc::UnboundedReceiver<String>,
    pending: Pending,
    events: mpsc::UnboundedSender<Event>,
) {
    loop {
        let alive = tokio::select! {
            incoming = socket.next() => match incoming {
                Some(Ok(Message::Text(text))) => sort(&text, &pending, &events),
                Some(Ok(_)) => true,
                Some(Err(_)) | None => false,
            },
            line = lines.recv() => match line {
                Some(line) => socket.send(Message::text(line)).await.is_ok(),
                None => false,
            },
        };
        if !alive {
            break;
        }
    }
    pending
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

/// The deepest nesting of `{` and `[` outside the strings of the text.
fn nesting(text: &str) -> usize {
    let (mut depth, mut deepest, mut quoted, mut escaped) = (0_usize, 0_usize, false, false);
    for byte in text.bytes() {
        if quoted {
            match (escaped, byte) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => quoted = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'{' | b'[' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

fn parse(text: &str) -> Option<Value> {
    if nesting(text) > MAX_NESTING {
        return None;
    }
    let mut reader = serde_json::Deserializer::from_str(text);
    reader.disable_recursion_limit();
    serde::Deserialize::deserialize(&mut reader).ok()
}

/// Gives an answer to the call that waits for it, or an event to the listener. `false` ends the
/// connection: the browser sent something that is not taken.
fn sort(text: &str, pending: &Pending, events: &mpsc::UnboundedSender<Event>) -> bool {
    let Some(message) = parse(text) else {
        return false;
    };
    if let Some(id) = message.get("id").and_then(Value::as_u64) {
        let waiting = pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
        if let Some(waiting) = waiting {
            let _ = waiting.send(answer(&message));
        }
        return true;
    }
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        return true;
    };
    let event = Event {
        method: method.to_owned(),
        params: message.get("params").cloned().unwrap_or(Value::Null),
        session: message
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned),
    };
    events.send(event).is_ok()
}

fn answer(message: &Value) -> Reply {
    match message.get("error") {
        Some(error) => Err(CdpError::Refused(error.to_string())),
        None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nesting_counts_brackets_outside_strings_only() {
        assert_eq!(nesting(r#"{"a":[1,{"b":"]]]]\"[["}]}"#), 3);
        assert_eq!(nesting(""), 0);
        assert_eq!(nesting("]]"), 0);
    }

    #[test]
    fn a_message_that_is_too_deep_or_not_json_is_not_taken() {
        let deep = format!(
            "{}{}",
            "[".repeat(MAX_NESTING + 1),
            "]".repeat(MAX_NESTING + 1)
        );
        assert!(parse(&deep).is_none());
        let fine = format!("{}{}", "[".repeat(300), "]".repeat(300));
        assert!(parse(&fine).is_some());
        assert!(parse("{").is_none());
    }

    #[test]
    fn an_answer_goes_to_the_call_that_waits_for_it_and_an_unknown_one_is_dropped() {
        let pending = Pending::default();
        let (events_tx, _events) = mpsc::unbounded_channel();
        let (tx, mut waiting) = oneshot::channel();
        pending.lock().unwrap().insert(7, tx);
        assert!(sort(r#"{"id":7,"result":{"a":1}}"#, &pending, &events_tx));
        assert_eq!(waiting.try_recv().unwrap().unwrap(), json!({"a": 1}));
        assert!(sort(r#"{"id":8,"result":{}}"#, &pending, &events_tx));
        assert!(sort(r#"{"nothing":1}"#, &pending, &events_tx));
    }

    #[test]
    fn an_event_goes_to_the_listener_and_bad_messages_end_the_connection() {
        let pending = Pending::default();
        let (events_tx, mut events) = mpsc::unbounded_channel();
        let with_session = r#"{"method":"Page.loadEventFired","params":{"t":1},"sessionId":"s"}"#;
        assert!(sort(with_session, &pending, &events_tx));
        let event = events.try_recv().unwrap();
        assert_eq!(
            (event.method.as_str(), event.session.as_deref()),
            ("Page.loadEventFired", Some("s"))
        );
        assert!(sort(r#"{"method":"Target.x"}"#, &pending, &events_tx));
        assert_eq!(events.try_recv().unwrap().params, Value::Null);
        assert!(!sort("{", &pending, &events_tx));
        drop(events);
        assert!(!sort(r#"{"method":"Target.y"}"#, &pending, &events_tx));
    }

    #[test]
    fn an_error_of_the_browser_is_a_refusal() {
        assert!(matches!(
            answer(&json!({"id": 1, "error": {"message": "no"}})),
            Err(CdpError::Refused(_))
        ));
        assert_eq!(answer(&json!({"id": 1})).unwrap(), Value::Null);
    }
}
