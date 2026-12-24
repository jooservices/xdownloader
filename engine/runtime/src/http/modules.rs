//! `/modules` and the settings of a module: read with the schema, change without a restart.
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::Path;
use axum::http::header;
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::{Extension, Json};
use bytes::Bytes;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::RwLock;
use utoipa::ToSchema;
use utoipa::openapi::schema::{AdditionalProperties, ObjectBuilder, Schema, Type};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{IfMatch, Problem, Routes, etag};
use xd_core::module::{Manifest, Registry};

use super::wire::{Failure, ProblemBody};
use crate::settings::Settings;

/// What the routes of the modules share.
pub struct Modules {
    registry: Arc<RwLock<Registry>>,
    manifests: Vec<Manifest>,
    settings: Arc<Settings>,
}

impl Modules {
    /// `manifests` of the modules of the engine, in the order they are listed.
    #[must_use]
    pub fn new(
        registry: Arc<RwLock<Registry>>,
        manifests: Vec<Manifest>,
        settings: Arc<Settings>,
    ) -> Self {
        Self {
            registry,
            manifests,
            settings,
        }
    }
}

/// One module of the engine.
#[derive(Serialize, ToSchema)]
pub(super) struct Module {
    id: String,
    name: String,
    enabled: bool,
    #[schema(value_type = String)]
    state: &'static str,
    needs: Vec<String>,
    failure: Option<Failure>,
}

/// The settings of a module with their schema; secrets are `{ "secret": true }`.
#[derive(Serialize, ToSchema)]
pub(super) struct Shown {
    #[schema(schema_with = any_object)]
    schema: Value,
    #[schema(schema_with = any_object)]
    value: Value,
}

/// The settings after a change.
#[derive(Serialize, ToSchema)]
pub(super) struct Changed {
    #[schema(schema_with = any_object)]
    value: Value,
}

/// An object with any properties.
fn any_object() -> Schema {
    let any = ObjectBuilder::new().schema_type(Type::Object);
    Schema::Object(
        any.additional_properties(Some(AdditionalProperties::FreeForm(true)))
            .build(),
    )
}

/// A module that did not start is `failed` with the reason as a value; the others are `running`.
fn listed(manifest: &Manifest, failed: &[(&'static str, String)]) -> Module {
    let failure = failed
        .iter()
        .find(|(id, _)| *id == manifest.id)
        .map(|(_, reason)| Failure {
            code: "module.failed".to_owned(),
            values: BTreeMap::from([("reason".to_owned(), reason.clone())]),
        });
    Module {
        id: manifest.id.to_owned(),
        name: manifest.id.to_owned(),
        enabled: true,
        state: if failure.is_some() {
            "failed"
        } else {
            "running"
        },
        needs: manifest
            .requires
            .iter()
            .map(|id| (*id).to_owned())
            .collect(),
        failure,
    }
}

/// The modules of the engine and how each one is.
#[utoipa::path(
    get,
    path = "/modules",
    responses((status = 200, description = "Done", body = Vec<Module>)),
)]
pub(super) async fn list(Extension(app): Extension<Arc<Modules>>) -> Json<Vec<Module>> {
    let registry = app.registry.read().await;
    let all = app.manifests.iter();
    Json(all.map(|man| listed(man, &registry.failed)).collect())
}

/// The schema and the value of the settings of a module. The `ETag` is its revision.
#[utoipa::path(
    get,
    path = "/modules/{id}/settings",
    params(("id" = String, Path)),
    responses(
        (status = 200, description = "Done", body = Shown),
        (status = 404, description = "module.missing", body = ProblemBody),
    ),
)]
pub(super) async fn settings(
    Extension(app): Extension<Arc<Modules>>,
    Path(id): Path<String>,
) -> Result<Response, Problem> {
    let (schema, value, revision) = app.settings.read(&id).await?;
    let headers = AppendHeaders([(header::ETAG, etag(revision))]);
    Ok((headers, Json(Shown { schema, value })).into_response())
}

/// Changes the settings with a merge patch. A value outside the schema is 422 `setting.invalid`
/// with the `field`; the revision of `If-Match` that is not the present one is 412 `revision.old`.
/// A body that is not a JSON object is 422 `setting.invalid` without a field. Without `If-Match` the change is made on the present revision.
#[utoipa::path(
    patch,
    path = "/modules/{id}/settings",
    params(("id" = String, Path), ("If-Match" = String, Header)),
    request_body(content = Object, content_type = "application/merge-patch+json"),
    responses(
        (status = 200, description = "Done", body = Changed),
        (status = 412, description = "revision.old", body = ProblemBody),
        (status = 422, description = "setting.invalid {field}", body = ProblemBody),
    ),
)]
pub(super) async fn change(
    Extension(app): Extension<Arc<Modules>>,
    Path(id): Path<String>,
    read: IfMatch,
    body: Bytes,
) -> Result<Json<Changed>, Problem> {
    let patch = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let value = app.settings.change(&id, patch, read.0).await?;
    Ok(Json(Changed { value }))
}

/// The routes of the module `modules`, without the `/api/v1` prefix.
#[must_use]
pub fn routes(app: Arc<Modules>) -> Routes {
    let router = OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(settings, change))
        .layer(Extension(app));
    Routes {
        module: "modules",
        router,
    }
}
