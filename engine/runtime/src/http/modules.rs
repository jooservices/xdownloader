//! `/modules` and the settings of a module: read with the schema, change without a restart.
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::{Extension, Json};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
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
    switch: Option<Arc<crate::modules::Modules>>,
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
            switch: None,
        }
    }

    /// The same routes, able to switch a module off and on while the engine runs.
    #[must_use]
    pub fn switching(mut self, switch: Arc<crate::modules::Modules>) -> Self {
        self.switch = Some(switch);
        self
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

/// The reason of a module that did not start; one that crashed has its own code.
fn failure_of(reason: &str) -> Failure {
    let code = if reason.starts_with(crate::modules::CRASHED) {
        "module.crashed"
    } else {
        "module.failed"
    };
    Failure {
        code: code.to_owned(),
        values: BTreeMap::from([("reason".to_owned(), reason.to_owned())]),
    }
}

/// A module that did not start or crashed is `failed` with the reason; one that is not up and
/// has no failure is `off`; the others are `running`.
fn listed(manifest: &Manifest, registry: &Registry) -> Module {
    let failure = registry
        .failed
        .iter()
        .find(|(id, _)| *id == manifest.id)
        .map(|(_, reason)| failure_of(reason));
    let up = registry.manifests().any(|man| man.id == manifest.id);
    let state = match (&failure, up) {
        (Some(_), _) => "failed",
        (None, true) => "running",
        (None, false) => "off",
    };
    Module {
        id: manifest.id.to_owned(),
        name: manifest.id.to_owned(),
        enabled: up,
        state,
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
    Json(all.map(|man| listed(man, &registry)).collect())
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

/// What a client sends to switch a module.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Switch {
    enabled: bool,
}

/// The modules that stopped.
#[derive(Serialize, ToSchema)]
pub(super) struct Stopped {
    #[schema(value_type = Vec<String>)]
    stopped: Vec<&'static str>,
}

/// Switches a module off or on. The modules that need it stop first and are named.
#[utoipa::path(
    patch,
    path = "/modules/{id}",
    params(("id" = String, Path)),
    request_body = Switch,
    responses(
        (status = 200, description = "Done", body = Stopped),
        (status = 404, description = "module.missing", body = ProblemBody),
        (status = 422, description = "setting.invalid {field}", body = ProblemBody),
        (status = 503, description = "engine.not_ready {part}", body = ProblemBody),
    ),
)]
pub(super) async fn switch(
    Extension(app): Extension<Arc<Modules>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Stopped>, Problem> {
    let Some(switch) = &app.switch else {
        return Err(
            Problem::new(StatusCode::SERVICE_UNAVAILABLE, "engine.not_ready")
                .with("part", "modules"),
        );
    };
    let wish: Switch = serde_json::from_slice(&body).map_err(|_| {
        Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "setting.invalid").with("field", "enabled")
    })?;
    let stopped = switch.switch(&id, wish.enabled).await?;
    Ok(Json(Stopped { stopped }))
}

/// The routes of the module `modules`, without the `/api/v1` prefix.
#[must_use]
pub fn routes(app: Arc<Modules>) -> Routes {
    let router = OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(switch))
        .routes(routes!(settings, change))
        .layer(Extension(app));
    Routes {
        module: "modules",
        router,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::Router;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use serde_json::json;
    use tokio::sync::broadcast;
    use tower::ServiceExt;
    use xd_api_kit::{ApiState, assemble};
    use xd_core::control::{Events, State};
    use xd_core::module::Module;
    use xd_platform_secrets::MemoryVault;

    use super::*;
    use crate::modules::tests::{Plain, Rig, crashy, plain, rig_with};

    struct Api {
        router: Router,
        rig: Rig,
        _dir: tempfile::TempDir,
    }

    async fn api(switching: bool, extra: Vec<Arc<dyn Module>>) -> Api {
        let rig = rig_with(extra).await;
        let dir = tempfile::tempdir().unwrap();
        let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
        let manifests: Vec<_> = rig.all.iter().map(|m| m.manifest()).collect();
        let vault = Arc::new(MemoryVault::new());
        let settings = Settings::open(pool.clone(), vault, &manifests).await;
        let app = Modules::new(rig.registry.clone(), manifests, Arc::new(settings.unwrap()));
        let app = if switching {
            app.switching(rig.modules.clone())
        } else {
            app
        };
        let events = Events(broadcast::channel(4).0);
        let state = ApiState {
            downloads: rig.fake.clone(),
            pool,
            events,
        };
        let (router, _) = assemble(vec![routes(Arc::new(app))], state);
        Api {
            router,
            rig,
            _dir: dir,
        }
    }

    impl Api {
        async fn call(&self, method: &str, uri: &str, body: &str) -> (StatusCode, Value) {
            let request = Request::builder()
                .method(method)
                .uri(format!("/api/v1{uri}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap();
            let response = self.router.clone().oneshot(request).await.unwrap();
            let (parts, body) = response.into_parts();
            let bytes = body.collect().await.unwrap().to_bytes();
            (parts.status, serde_json::from_slice(&bytes).unwrap())
        }

        async fn shown(&self, id: &str) -> Value {
            let (_, all) = self.call("GET", "/modules", "").await;
            all.as_array()
                .unwrap()
                .iter()
                .find(|m| m["id"] == id)
                .unwrap()
                .clone()
        }
    }

    #[tokio::test]
    async fn switching_off_a_module_names_the_modules_that_need_it() {
        let api = api(true, Vec::new()).await;
        let (status, body) = api
            .call("PATCH", "/modules/http", r#"{"enabled":false}"#)
            .await;
        assert_eq!(
            (status, body),
            (StatusCode::OK, json!({"stopped": ["video", "http"]}))
        );
        for id in ["http", "video"] {
            let shown = api.shown(id).await;
            assert_eq!(shown["state"], "off");
            assert_eq!(shown["enabled"], false);
            assert_eq!(shown["failure"], Value::Null);
        }
        assert_eq!(api.shown("other").await["state"], "running");
        let (status, body) = api
            .call("PATCH", "/modules/http", r#"{"enabled":true}"#)
            .await;
        assert_eq!((status, body), (StatusCode::OK, json!({"stopped": []})));
        assert_eq!(api.shown("http").await["state"], "running");
    }

    #[tokio::test]
    async fn a_download_of_a_source_that_is_off_waits_and_is_queued_when_it_is_on() {
        let api = api(true, Vec::new()).await;
        let id = api.rig.fake.add("http://h/a");
        api.call("PATCH", "/modules/http", r#"{"enabled":false}"#)
            .await;
        let held = (State::Held, Some("source.off".to_owned()));
        assert_eq!(api.rig.fake.state(&id), held);
        api.call("PATCH", "/modules/http", r#"{"enabled":true}"#)
            .await;
        assert_eq!(api.rig.fake.state(&id), (State::Queued, None));
    }

    #[tokio::test]
    async fn a_module_that_is_missing_or_asked_wrongly_is_a_problem() {
        let api = api(true, Vec::new()).await;
        let (status, body) = api
            .call("PATCH", "/modules/nothing", r#"{"enabled":true}"#)
            .await;
        assert_eq!(
            (status, &body["code"]),
            (StatusCode::NOT_FOUND, &json!("module.missing"))
        );
        for wrong in ["", "{}", r#"{"enabled":1}"#, r#"{"enabled":true,"x":1}"#] {
            let (status, body) = api.call("PATCH", "/modules/http", wrong).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(body["code"], "setting.invalid");
            assert_eq!(body["values"]["field"], "enabled");
        }
        assert_eq!(api.shown("http").await["state"], "running");
    }

    #[tokio::test]
    async fn without_a_switch_the_route_is_not_ready() {
        let api = api(false, Vec::new()).await;
        let (status, body) = api
            .call("PATCH", "/modules/http", r#"{"enabled":false}"#)
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["code"], "engine.not_ready");
        assert_eq!(body["values"]["part"], "modules");
    }

    #[tokio::test(start_paused = true)]
    async fn a_module_that_panics_four_times_is_failed_and_other_downloads_go_on() {
        let api = api(true, Vec::new()).await;
        let download = api.rig.fake.add("http://h/a");
        for wait in [1000, 5000, 15000, 100] {
            let task = tokio::spawn(async { panic!("the task crashed") });
            api.rig.modules.watch("other", task);
            tokio::time::sleep(Duration::from_millis(wait + 100)).await;
        }
        let shown = api.shown("other").await;
        assert_eq!(shown["state"], "failed");
        assert_eq!(shown["failure"]["code"], "module.crashed");
        assert_eq!(api.rig.fake.state(&download), (State::Queued, None));
        assert_eq!(api.shown("http").await["state"], "running");
    }

    #[tokio::test(start_paused = true)]
    async fn a_module_whose_own_task_panics_four_times_shows_module_crashed() {
        let api = api(true, vec![crashy(4)]).await;
        let download = api.rig.fake.add("http://h/a");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(api.shown("crashy").await["state"], "failed");
        tokio::time::sleep(Duration::from_secs(25)).await;
        let shown = api.shown("crashy").await;
        assert_eq!(shown["state"], "failed");
        assert_eq!(shown["failure"]["code"], "module.crashed");
        assert_eq!(api.rig.fake.state(&download), (State::Queued, None));
        assert_eq!(api.shown("http").await["state"], "running");
    }

    #[tokio::test]
    async fn a_module_that_did_not_start_is_failed_with_its_reason() {
        let bad = Plain {
            fail: true,
            ..plain("bad", &[])
        };
        let api = api(true, vec![Arc::new(bad)]).await;
        let shown = api.shown("bad").await;
        assert_eq!(shown["state"], "failed");
        assert_eq!(shown["failure"]["code"], "module.failed");
        assert_eq!(shown["failure"]["values"]["reason"], "no luck");
    }
}
