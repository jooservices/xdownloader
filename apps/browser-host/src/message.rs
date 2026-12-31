//! The messages between the extension and the host, as JSON with a `type` field.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The version of this protocol; `Hello` of the browser must carry it.
pub const VERSION: u32 = 1;

/// The code when the engine is not running and cannot be started.
pub const ENGINE_NOT_STARTED: &str = "engine.not_started";
/// The code when the browser speaks another version of the protocol.
pub const HOST_VERSION: &str = "host.version";
/// The code of a message that the host cannot read or send on.
pub const HOST_BAD_MESSAGE: &str = "host.bad_message";
/// The code of an answer that does not fit in one message to the browser.
pub const HOST_TOO_BIG: &str = "host.too_big";

/// What the extension sends.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromBrowser {
    /// The first message; the host answers `Hello` or `Fail` with `host.version`.
    Hello { version: u32 },
    /// One call of the API; `path` is below `/api/v1`.
    Call {
        id: u64,
        method: String,
        path: String,
        #[serde(default)]
        headers: Vec<(String, String)>,
        #[serde(default)]
        body: Value,
    },
    /// Pass the events of these kinds on; an empty list means all.
    Listen { kinds: Vec<String> },
}

/// What the host sends.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToBrowser {
    /// The answer to `Hello`, with the known engine version and port (empty/absent when unknown).
    Hello {
        version: u32,
        engine: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
    },
    /// The answer of the engine to a call.
    Reply { id: u64, status: u16, body: Value },
    /// One event of the engine.
    Event { event: Value },
    /// A call or the session failed; `id` is 0 when no call is meant.
    Fail { id: u64, code: String },
}

impl ToBrowser {
    /// A failure with a code.
    #[must_use]
    pub fn fail(id: u64, code: &str) -> Self {
        Self::Fail {
            id,
            code: code.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_call_is_read_with_defaults() {
        let call: FromBrowser = serde_json::from_value(
            json!({"type": "call", "id": 7, "method": "GET", "path": "/health"}),
        )
        .unwrap();
        assert_eq!(
            call,
            FromBrowser::Call {
                id: 7,
                method: "GET".into(),
                path: "/health".into(),
                headers: vec![],
                body: Value::Null,
            }
        );
    }

    #[test]
    fn every_message_has_its_type() {
        let hello = serde_json::to_value(FromBrowser::Hello { version: 1 }).unwrap();
        assert_eq!(hello, json!({"type": "hello", "version": 1}));
        let listen: FromBrowser =
            serde_json::from_value(json!({"type": "listen", "kinds": ["a"]})).unwrap();
        assert_eq!(
            listen,
            FromBrowser::Listen {
                kinds: vec!["a".into()]
            }
        );
        let reply = ToBrowser::Reply {
            id: 1,
            status: 200,
            body: json!({}),
        };
        assert_eq!(serde_json::to_value(reply).unwrap()["type"], "reply");
        let event = ToBrowser::Event { event: json!(1) };
        assert_eq!(serde_json::to_value(event).unwrap()["type"], "event");
        let hello = ToBrowser::Hello {
            version: 1,
            engine: "0.1.0".into(),
            port: Some(17485),
        };
        assert_eq!(
            serde_json::to_value(hello).unwrap(),
            json!({"type": "hello", "version": 1, "engine": "0.1.0", "port": 17485})
        );
        let hello = ToBrowser::Hello {
            version: 1,
            engine: String::new(),
            port: None,
        };
        assert_eq!(
            serde_json::to_value(hello).unwrap(),
            json!({"type": "hello", "version": 1, "engine": ""})
        );
        assert_eq!(
            serde_json::to_value(ToBrowser::fail(3, ENGINE_NOT_STARTED)).unwrap(),
            json!({"type": "fail", "id": 3, "code": "engine.not_started"})
        );
    }

    #[test]
    fn the_codes_have_a_dot() {
        for code in [
            ENGINE_NOT_STARTED,
            HOST_VERSION,
            HOST_BAD_MESSAGE,
            HOST_TOO_BIG,
        ] {
            assert!(code.contains('.'));
        }
    }
}
