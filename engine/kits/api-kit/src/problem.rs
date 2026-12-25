use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use utoipa::openapi::RefOr;
use utoipa::openapi::schema::{ObjectBuilder, Schema, SchemaType, Type};
use utoipa::{PartialSchema, ToSchema};
use xd_core::control::{ControlError, Failure};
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

/// What the core refused, as the problem that the Downloads API answers with. A denial is 403
/// `gate.denied` and names the code of the gate in its value `code`.
impl From<ControlError> for Problem {
    fn from(error: ControlError) -> Self {
        let status = match error {
            ControlError::NotFound => StatusCode::NOT_FOUND,
            ControlError::NotResumable => StatusCode::CONFLICT,
            ControlError::Conflict { .. } => StatusCode::PRECONDITION_FAILED,
            ControlError::Denied { .. } => StatusCode::FORBIDDEN,
        };
        let made = Self::from_failure(status, Failure::new(error.code()));
        match error {
            ControlError::Conflict { current } => made.with("current", current),
            ControlError::Denied { code } => Self::new(status, "gate.denied").with("code", code),
            _ => made,
        }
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

/// How the API file describes every error, so a route can name it as the body of its answer.
impl PartialSchema for Problem {
    fn schema() -> RefOr<Schema> {
        let text = || ObjectBuilder::new().schema_type(Type::String);
        let values = ObjectBuilder::new()
            .schema_type(Type::Object)
            .additional_properties(Some(text()));
        let fields = ObjectBuilder::new()
            .property(
                "type",
                ObjectBuilder::new().schema_type(SchemaType::AnyValue),
            )
            .property("status", ObjectBuilder::new().schema_type(Type::Integer))
            .property("code", text())
            .property("values", values)
            .property("request_id", text());
        ["type", "status", "code", "values", "request_id"]
            .into_iter()
            .fold(fields, ObjectBuilder::required)
            .into()
    }
}

impl ToSchema for Problem {}
