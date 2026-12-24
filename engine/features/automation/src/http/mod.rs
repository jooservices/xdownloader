//! `/webhooks`: the receivers of signed messages.

use std::collections::BTreeMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{ApiState, Guarded, Problem, Role, Routes};
use xd_core::control::Event;

use crate::app::delivery::Sender;
use crate::app::webhook::{is_event_name, payload};
use crate::store::{self, Webhook};

fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "webhook.missing")
}

fn invalid(field: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "webhook.invalid").with("field", field)
}

/// 32 hexadecimal digits from the random keys of the system.
fn random() -> String {
    let part = || RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", part(), part())
}

fn read<T: serde::de::DeserializeOwned>(body: &Bytes) -> Result<T, Problem> {
    serde_json::from_slice(body).map_err(|_| invalid("body"))
}

fn checked_url(url: &str) -> Result<(), Problem> {
    let parsed = url::Url::parse(url).map_err(|_| invalid("url"))?;
    let web = matches!(parsed.scheme(), "http" | "https") && parsed.host().is_some();
    web.then_some(()).ok_or_else(|| invalid("url"))
}

fn checked_events(events: &[String]) -> Result<(), Problem> {
    let good = !events.is_empty() && events.iter().all(|name| is_event_name(name));
    good.then_some(()).ok_or_else(|| invalid("events"))
}

/// What the user sends to add a webhook.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    url: String,
    events: Vec<String>,
}

/// What the user sends to change a webhook: the fields that change.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Change {
    url: Option<String>,
    events: Option<Vec<String>>,
    enabled: Option<bool>,
}

/// A new webhook and its secret, which is shown only now.
#[derive(Serialize, ToSchema)]
pub(crate) struct Created {
    webhook: Webhook,
    secret: String,
}

/// A code and its values.
#[derive(Serialize, ToSchema)]
#[schema(as = Failure)]
pub(crate) struct Fail {
    code: String,
    values: BTreeMap<String, String>,
}

/// How a test message went.
#[derive(Serialize, ToSchema)]
pub(crate) struct Tested {
    status: Option<i64>,
    problem: Option<Fail>,
}

impl Change {
    fn apply(self, mut hook: Webhook) -> Result<Webhook, Problem> {
        if let Some(url) = self.url {
            checked_url(&url)?;
            hook.url = url;
        }
        if let Some(events) = self.events {
            checked_events(&events)?;
            hook.events = events;
        }
        hook.enabled = self.enabled.unwrap_or(hook.enabled);
        Ok(hook)
    }
}

/// All webhooks.
#[utoipa::path(
    get,
    path = "/webhooks",
    responses((status = 200, description = "Done", body = Vec<Webhook>)),
)]
async fn list(State(api): State<ApiState>) -> Result<Json<Vec<Webhook>>, Problem> {
    Ok(Json(store::all(&api.pool).await?))
}

/// Adds a webhook. The secret is shown once.
#[utoipa::path(
    post,
    path = "/webhooks",
    request_body = Input,
    responses(
        (status = 201, description = "Created", body = Created),
        (status = 422, description = "webhook.invalid {field}", body = Problem),
    ),
)]
async fn add(
    State(api): State<ApiState>,
    Extension(sender): Extension<Arc<Sender>>,
    body: Bytes,
) -> Result<(StatusCode, Json<Created>), Problem> {
    let input = read::<Input>(&body)?;
    checked_url(&input.url)?;
    checked_events(&input.events)?;
    let id = format!("wh_{}", random());
    let secret = format!("whsec_{}", random());
    let reference = sender
        .keep(&format!("webhook/{id}"), secret.clone())
        .await
        .map_err(|failure| Problem::from_failure(StatusCode::SERVICE_UNAVAILABLE, failure))?;
    let webhook = Webhook {
        id,
        url: input.url,
        events: input.events,
        enabled: true,
        last_status: None,
    };
    store::insert(&api.pool, &webhook, &reference).await?;
    Ok((StatusCode::CREATED, Json(Created { webhook, secret })))
}

/// Changes the fields of a webhook that are sent.
#[utoipa::path(
    patch,
    path = "/webhooks/{id}",
    params(("id" = String, Path)),
    request_body = Change,
    responses(
        (status = 200, description = "Done", body = Webhook),
        (status = 404, description = "webhook.missing", body = Problem),
        (status = 422, description = "webhook.invalid {field}", body = Problem),
    ),
)]
async fn change(
    State(api): State<ApiState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Webhook>, Problem> {
    let (found, _) = store::one(&api.pool, &id).await?.ok_or_else(missing)?;
    let hook = read::<Change>(&body)?.apply(found)?;
    store::update(&api.pool, &hook).await?;
    Ok(Json(hook))
}

/// Removes a webhook, its waiting messages and its secret.
#[utoipa::path(
    delete,
    path = "/webhooks/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 204, description = "Done"),
        (status = 404, description = "webhook.missing", body = Problem),
    ),
)]
async fn remove(
    State(api): State<ApiState>,
    Extension(sender): Extension<Arc<Sender>>,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    let reference = store::delete(&api.pool, &id).await?.ok_or_else(missing)?;
    sender.forget(&reference).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Sends a test message to the webhook now.
#[utoipa::path(
    post,
    path = "/webhooks/{id}/tests",
    params(("id" = String, Path)),
    responses(
        (status = 200, description = "Done", body = Tested),
        (status = 404, description = "webhook.missing", body = Problem),
    ),
)]
async fn test(
    State(api): State<ApiState>,
    Extension(sender): Extension<Arc<Sender>>,
    Path(id): Path<String>,
) -> Result<Json<Tested>, Problem> {
    let (hook, reference) = store::one(&api.pool, &id).await?.ok_or_else(missing)?;
    let event = Event::Module {
        name: "automation.test".to_owned(),
        version: 1,
        subject: id,
        data: Value::Null,
    };
    let (at, millis) = crate::app::delivery::clock();
    let body = payload(0, millis, &event);
    let answer = sender.post(&hook.url, &reference, 0, body, at).await;
    let tested = match answer {
        Ok(status) => Tested {
            status: Some(i64::from(status)),
            problem: None,
        },
        Err(failure) => Tested {
            status: None,
            problem: Some(Fail {
                code: failure.code,
                values: failure.values,
            }),
        },
    };
    Ok(Json(tested))
}

/// The routes of `/webhooks` with the role that each needs: only an admin.
#[must_use]
pub fn routes(sender: Arc<Sender>) -> Guarded {
    let router = OpenApiRouter::new()
        .routes(routes!(list, add))
        .routes(routes!(change, remove))
        .routes(routes!(test))
        .layer(Extension(sender));
    let needs = BTreeMap::from([
        ((Method::GET, "/webhooks"), Role::Admin),
        ((Method::POST, "/webhooks"), Role::Admin),
        ((Method::PATCH, "/webhooks/{id}"), Role::Admin),
        ((Method::DELETE, "/webhooks/{id}"), Role::Admin),
        ((Method::POST, "/webhooks/{id}/tests"), Role::Admin),
    ]);
    Guarded {
        routes: Routes {
            module: crate::MODULE,
            router,
        },
        needs,
    }
}
