use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use xd_core::control::Failure;
use xd_store_kit::StoreError;

/// The error of every route: `application/problem+json` with a stable code and its values.
///
/// The body is `{ type: "about:blank", status, code, values, request_id }`; the kit adds `type` and
/// `request_id`. A sentence for people is never part of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The HTTP status.
    pub status: StatusCode,
    /// The stable code, for example `revision.old`.
    pub code: Cow<'static, str>,
    /// Numbers and names for the sentence a client words in its own language.
    pub values: BTreeMap<String, String>,
}

impl Problem {
    /// A problem without values.
    #[must_use]
    pub fn new(status: StatusCode, code: &'static str) -> Self {
        Self {
            status,
            code: Cow::Borrowed(code),
            values: BTreeMap::new(),
        }
    }

    /// The same problem with one more value.
    #[must_use]
    pub fn with(mut self, key: &str, value: impl ToString) -> Self {
        self.values.insert(key.to_string(), value.to_string());
        self
    }

    /// The failure of the core as the error of a route; the route names the status that the API
    /// file gives to this code.
    #[must_use]
    pub fn from_failure(status: StatusCode, failure: Failure) -> Self {
        Self {
            status,
            code: Cow::Owned(failure.code),
            values: failure.values,
        }
    }
}

impl From<StoreError> for Problem {
    fn from(error: StoreError) -> Self {
        let status = match error {
            StoreError::Full => StatusCode::INSUFFICIENT_STORAGE,
            StoreError::Busy => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self::new(status, error.code())
    }
}

/// A new id for every answer: the start time of the process and a counter, in hex.
fn request_id() -> String {
    static START: LazyLock<u128> = LazyLock::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos())
    });
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    format!("req_{:x}_{count:x}", *START)
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let body = json!({
            "type": "about:blank",
            "status": self.status.as_u16(),
            "code": self.code,
            "values": self.values,
            "request_id": request_id(),
        });
        let mut response = (self.status, Json(body)).into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        response
    }
}
