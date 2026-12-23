use std::collections::{HashMap, HashSet};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use axum::Json;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use utoipa::openapi::{InfoBuilder, OpenApi, OpenApiBuilder};
use utoipa_axum::router::OpenApiRouter;

use crate::ApiState;

const PREFIX: &str = "/api/v1";

/// The routes of one module.
pub struct Routes {
    /// Name of the module; the [`Switch`] knows it by this name.
    pub module: &'static str,
    /// The routes with their description, without the `/api/v1` prefix.
    pub router: OpenApiRouter<ApiState>,
}

/// The modules that are on. A route of a module that is off answers 404 `module.off`.
#[derive(Clone)]
pub struct Switch(Arc<RwLock<HashSet<String>>>);

impl Switch {
    /// A switch with these modules on.
    pub fn new<'a>(on: impl IntoIterator<Item = &'a str>) -> Self {
        let set = on.into_iter().map(str::to_string).collect();
        Self(Arc::new(RwLock::new(set)))
    }

    /// Is the module on?
    #[must_use]
    pub fn is_on(&self, module: &str) -> bool {
        self.read().contains(module)
    }

    /// Switch a module on or off.
    pub fn set(&self, module: &str, on: bool) {
        let mut set = self.write();
        if on {
            set.insert(module.to_string());
        } else {
            set.remove(module);
        }
    }

    // A panic of another holder poisons the lock; the set of names is still sound.
    fn read(&self) -> RwLockReadGuard<'_, HashSet<String>> {
        self.0.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, HashSet<String>> {
        self.0.write().unwrap_or_else(PoisonError::into_inner)
    }
}

fn module_off() -> Response {
    let body = json!({
        "type": "about:blank",
        "status": 404,
        "code": "module.off",
        "values": {},
        "request_id": "",
    });
    let mut response = (StatusCode::NOT_FOUND, Json(body)).into_response();
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/problem+json"),
    );
    response
}

async fn gate(
    State((switch, module)): State<(Switch, &'static str)>,
    request: Request,
    next: Next,
) -> Response {
    if switch.is_on(module) {
        next.run(request).await
    } else {
        module_off()
    }
}

/// The router of all modules under `/api/v1`, with its description.
///
/// # Panics
/// When a path is given by two modules.
fn build(all: Vec<Routes>, switch: &Switch) -> OpenApiRouter<ApiState> {
    let mut owners: HashMap<String, &'static str> = HashMap::new();
    let mut joined = OpenApiRouter::new();
    for routes in all {
        for path in routes.router.get_openapi().paths.paths.keys() {
            if let Some(first) = owners.insert(path.clone(), routes.module) {
                panic!(
                    "path {path} is in modules {first} and {}; a path may belong to one module",
                    routes.module
                );
            }
        }
        let guarded = routes
            .router
            .layer(from_fn_with_state((switch.clone(), routes.module), gate));
        joined = joined.merge(guarded);
    }
    OpenApiRouter::with_openapi(base()).nest(PREFIX, joined)
}

fn base() -> OpenApi {
    OpenApiBuilder::new()
        .info(
            InfoBuilder::new()
                .title("xDownloader")
                .version("1.0.0")
                .build(),
        )
        .build()
}

/// Joins the routes of the modules under `/api/v1`. Every module is on.
///
/// # Panics
/// When a path is given by two modules.
pub fn assemble(all: Vec<Routes>, state: ApiState) -> (Router, OpenApi) {
    let switch = Switch::new(all.iter().map(|r| r.module));
    assemble_with(all, state, switch)
}

/// Like [`assemble`], with a switch that the caller keeps to turn modules on and off.
///
/// # Panics
/// When a path is given by two modules.
pub fn assemble_with(all: Vec<Routes>, state: ApiState, switch: Switch) -> (Router, OpenApi) {
    let (router, api) = build(all, &switch).split_for_parts();
    (router.with_state(state), api)
}

/// The description of the routes alone, for the binary and the gate.
///
/// # Panics
/// When a path is given by two modules.
#[must_use]
pub fn document(all: Vec<Routes>) -> OpenApi {
    build(all, &Switch::new([])).into_openapi()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_switch_survives_a_panic_while_it_is_written() {
        let switch = Switch::new(["a"]);
        let other = switch.clone();
        let _ = std::thread::spawn(move || {
            let _guard = other.write();
            panic!("poison");
        })
        .join();
        assert!(switch.is_on("a"));
        switch.set("b", true);
        assert!(switch.is_on("b"));
    }
}
