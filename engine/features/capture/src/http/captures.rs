//! `/captures`: the clicks of the browser that the engine is asked to take.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::{Extension, Json};
use utoipa_axum::{router::OpenApiRouter, routes};
use xd_api_kit::{Actor, ApiState, Guarded, Problem, Role, Routes};

use crate::app::captures::{Dropped, Offer, drop_capture, look, offer};
use crate::app::challenge::{Challenges, Never};
use crate::app::policy::{MissedStore, current as current_policy};
use crate::app::rules::RuleBook;
use crate::domain::capture::Capture;
use crate::domain::input::{CaptureInput, key_of};
use crate::domain::policy::{Decision, decide_with};

fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "capture.missing")
}

fn invalid(field: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "link.invalid").with("field", field)
}

/// Clock returning milliseconds since 1970 UTC.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// What the decision of `POST /captures` reads and writes besides the policy.
#[derive(Clone)]
pub(crate) struct Shared {
    missed: Arc<MissedStore>,
    book: Arc<RuleBook>,
}

/// How the routes find out that a server wants a human check.
pub type Looking = Arc<dyn Challenges>;

fn now() -> i64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}

impl From<Offer> for Problem {
    fn from(error: Offer) -> Self {
        match error {
            Offer::Refused(reason) => {
                Self::new(StatusCode::FORBIDDEN, "capture.refused").with("reason", reason)
            }
            Offer::Store(error) => error.into(),
        }
    }
}

impl From<Dropped> for Problem {
    fn from(error: Dropped) -> Self {
        match error {
            Dropped::Confirmed => Self::new(StatusCode::CONFLICT, "capture.confirmed"),
            Dropped::Control(error) => error.into(),
            Dropped::Store(error) => error.into(),
        }
    }
}

/// Takes the click and makes a download of it. The same `Idempotency-Key` within 3 seconds is the
/// same capture; without a key the engine makes it from method, link and body.
#[utoipa::path(
    post,
    path = "/captures",
    params(("Idempotency-Key" = Option<String>, Header)),
    request_body = CaptureInput,
    responses(
        (status = 201, description = "Created", body = Capture),
        (status = 403, description = "capture.refused {reason}", body = Problem),
        (status = 422, description = "link.invalid", body = Problem),
    )
)]
pub(crate) async fn post(
    State(api): State<ApiState>,
    Extension(clock): Extension<Clock>,
    Extension(challenges): Extension<Looking>,
    Extension(shared): Extension<Shared>,
    actor: Actor,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<Capture>), Problem> {
    let input: CaptureInput = serde_json::from_slice(&body).map_err(|_| invalid("body"))?;
    let Shared { missed, book } = shared;
    let check = input.policy_seen();
    let new = input.into_new(&actor.user).map_err(invalid)?;
    let at = clock();
    if let Some((seen, page)) = check {
        let policy = current_policy(&api.pool).await?.into_policy();
        if let Decision::Leave { reason } = decide_with(&policy, &book.rules(), &seen) {
            missed.record_refused(&seen.link, &page, &seen.name, &seen.site, reason, at);
            return Err(Offer::Refused(reason.name().to_owned()).into());
        }
    }
    let key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .map_or_else(|| key_of(&new.request), str::to_owned);
    let made = offer(&api.pool, api.downloads.as_ref(), &key, new, at).await?;
    let shown = look(
        &api.pool,
        api.downloads.as_ref(),
        &api.events,
        challenges.as_ref(),
        &made.id,
    )
    .await?
    .unwrap_or(made);
    Ok((StatusCode::CREATED, Json(shown)))
}

/// One capture and how far it is.
#[utoipa::path(
    get,
    path = "/captures/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 200, description = "Done", body = Capture),
        (status = 404, description = "capture.missing", body = Problem),
    )
)]
pub(crate) async fn get(
    State(api): State<ApiState>,
    Extension(challenges): Extension<Looking>,
    Path(id): Path<String>,
) -> Result<Json<Capture>, Problem> {
    let found = look(
        &api.pool,
        api.downloads.as_ref(),
        &api.events,
        challenges.as_ref(),
        &id,
    )
    .await?;
    found.map(Json).ok_or_else(missing)
}

/// Drops a capture before its data is on the disk: the engine forgets it and the browser goes on.
#[utoipa::path(
    delete,
    path = "/captures/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 204, description = "Done"),
        (status = 404, description = "capture.missing", body = Problem),
        (status = 409, description = "capture.confirmed", body = Problem),
    )
)]
pub(crate) async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    match drop_capture(&api.pool, api.downloads.as_ref(), &id).await? {
        true => Ok(StatusCode::NO_CONTENT),
        false => Err(missing()),
    }
}

/// The routes of this part: a viewer reads, a member offers and drops.
pub fn routes() -> Guarded {
    routes_with_clock(Arc::new(now))
}

/// The routes of this part using `clock` for the duplicate-click window.
pub fn routes_with_clock(clock: Clock) -> Guarded {
    routes_looking(clock, Arc::new(Never))
}

/// The routes that use `challenges` to see a human check.
pub fn routes_checking(challenges: Looking) -> Guarded {
    routes_looking(Arc::new(now), challenges)
}

/// The routes using `clock` for the duplicate-click window and `challenges` to see a human check.
pub fn routes_looking(clock: Clock, challenges: Looking) -> Guarded {
    routes_full(clock, challenges, Arc::new(MissedStore::new()))
}

/// The routes using `clock`, `challenges`, and a shared [`MissedStore`] for policy refusals.
pub fn routes_full(clock: Clock, challenges: Looking, missed: Arc<MissedStore>) -> Guarded {
    routes_ruled(clock, challenges, missed, Arc::new(RuleBook::empty()))
}

/// [`routes_full`] with the [`RuleBook`] of signed site rules that every decision reads.
pub fn routes_ruled(
    clock: Clock,
    challenges: Looking,
    missed: Arc<MissedStore>,
    book: Arc<RuleBook>,
) -> Guarded {
    let router = OpenApiRouter::new()
        .routes(routes!(post))
        .routes(routes!(get, delete))
        .layer(Extension(clock))
        .layer(Extension(challenges))
        .layer(Extension(Shared { missed, book }));
    Guarded {
        routes: Routes {
            module: "capture",
            router,
        },
        needs: BTreeMap::from([
            ((Method::POST, "/captures"), Role::Member),
            ((Method::GET, "/captures/{id}"), Role::Viewer),
            ((Method::DELETE, "/captures/{id}"), Role::Member),
        ]),
    }
}
