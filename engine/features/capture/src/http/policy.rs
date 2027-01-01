//! `/capture-policy` and `/captures/missed`: reading and updating capture rules, and reporting or
//! listing missed captures.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::Value;
use utoipa_axum::{router::OpenApiRouter, routes};
use xd_api_kit::{ApiState, Guarded, IfMatch, Problem, Role, Routes, etag};

use crate::app::policy::{MissedStore, PolicyError, PolicyPatch, current, update};
use crate::domain::policy::{CaptureMiss, CapturePolicy};
use crate::http::captures::Clock;

const KNOWN_FIELDS: [&str; 12] = [
    "enabled",
    "types",
    "min_bytes",
    "skip_sites",
    "hidden_button_sites",
    "bypass_key",
    "private_windows",
    "take_inline",
    "clipboard",
    "update_rules",
    "site_rules",
    "revision",
];

fn now() -> i64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}

fn setting_invalid(field: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "setting.invalid").with("field", field)
}

impl From<PolicyError> for Problem {
    fn from(error: PolicyError) -> Self {
        match error {
            PolicyError::RevisionOld => Self::new(StatusCode::PRECONDITION_FAILED, "revision.old"),
            PolicyError::Invalid(field) => setting_invalid(field),
            PolicyError::Store(error) => error.into(),
        }
    }
}

fn parse_patch(body: &[u8]) -> Result<PolicyPatch, Problem> {
    let value: Value = serde_json::from_slice(body).map_err(|_| setting_invalid("body"))?;
    let Some(map) = value.as_object() else {
        return Err(setting_invalid("body"));
    };
    if let Some(unknown) = map.keys().find(|key| !KNOWN_FIELDS.contains(&key.as_str())) {
        return Err(setting_invalid(unknown));
    }
    match serde_json::from_value::<PolicyPatch>(value.clone()) {
        Ok(patch) => Ok(patch),
        Err(_) => Err(setting_invalid(first_bad_field(map))),
    }
}

fn first_bad_field(map: &serde_json::Map<String, Value>) -> &str {
    for (key, val) in map {
        let probe = Value::Object(serde_json::Map::from_iter([(key.clone(), val.clone())]));
        if serde_json::from_value::<PolicyPatch>(probe).is_err() {
            return key.as_str();
        }
    }
    "body"
}

fn shown_policy(policy: CapturePolicy) -> Response {
    let headers = AppendHeaders([(header::ETAG, etag(policy.revision))]);
    (headers, Json(policy)).into_response()
}

/// Returns the current capture policy and its `ETag` revision.
#[utoipa::path(
    get,
    path = "/capture-policy",
    responses(
        (status = 200, description = "Done", body = CapturePolicy),
    )
)]
pub(crate) async fn get_policy(State(api): State<ApiState>) -> Result<Response, Problem> {
    let policy = current(&api.pool).await?;
    Ok(shown_policy(policy))
}

/// Updates fields of the capture policy when `If-Match` matches the current revision.
#[utoipa::path(
    patch,
    path = "/capture-policy",
    params(("If-Match" = String, Header)),
    request_body = PolicyPatch,
    responses(
        (status = 200, description = "Done", body = CapturePolicy),
        (status = 412, description = "revision.old", body = Problem),
        (status = 422, description = "setting.invalid {field}", body = Problem),
    )
)]
pub(crate) async fn patch_policy(
    State(api): State<ApiState>,
    read: IfMatch,
    body: Bytes,
) -> Result<Response, Problem> {
    let expected = read.required()?;
    let patch = parse_patch(&body)?;
    let updated = update(&api.pool, &api.events, expected, patch).await?;
    Ok(shown_policy(updated))
}

/// Query parameters for `GET /captures/missed`.
#[derive(Deserialize)]
pub(crate) struct MissedQuery {
    minutes: Option<i64>,
}

/// Returns missed captures from the last `minutes` (default 10), newest first, up to 100 entries.
#[utoipa::path(
    get,
    path = "/captures/missed",
    params(("minutes" = Option<i64>, Query)),
    responses(
        (status = 200, description = "Done", body = Vec<CaptureMiss>),
    )
)]
pub(crate) async fn get_missed(
    Extension(clock): Extension<Clock>,
    Extension(missed): Extension<Arc<MissedStore>>,
    Query(query): Query<MissedQuery>,
) -> Json<Vec<CaptureMiss>> {
    Json(missed.list(clock(), query.minutes))
}

/// Records a link that the extension left to the browser, with the reason.
#[utoipa::path(
    post,
    path = "/captures/missed",
    request_body = CaptureMiss,
    responses(
        (status = 204, description = "Done"),
    )
)]
pub(crate) async fn post_missed(
    Extension(clock): Extension<Clock>,
    Extension(missed): Extension<Arc<MissedStore>>,
    body: Bytes,
) -> Result<StatusCode, Problem> {
    let miss: CaptureMiss = serde_json::from_slice(&body).map_err(|_| setting_invalid("body"))?;
    missed.record(miss, clock());
    Ok(StatusCode::NO_CONTENT)
}

/// Policy and missed-capture routes with the real clock and a fresh missed store.
pub fn routes() -> Guarded {
    routes_with(Arc::new(now), Arc::new(MissedStore::new()))
}

/// Policy and missed-capture routes sharing `clock` and `missed` with `/captures`.
pub fn routes_with(clock: Clock, missed: Arc<MissedStore>) -> Guarded {
    let router = OpenApiRouter::new()
        .routes(routes!(get_policy, patch_policy))
        .routes(routes!(get_missed, post_missed))
        .layer(Extension(clock))
        .layer(Extension(missed));
    Guarded {
        routes: Routes {
            module: "capture",
            router,
        },
        needs: BTreeMap::from([
            ((Method::GET, "/capture-policy"), Role::Viewer),
            ((Method::PATCH, "/capture-policy"), Role::Admin),
            ((Method::GET, "/captures/missed"), Role::Viewer),
            ((Method::POST, "/captures/missed"), Role::Member),
        ]),
    }
}
