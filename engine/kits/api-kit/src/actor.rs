use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::Arc;

use axum::extract::{FromRequestParts, MatchedPath, Request};
use axum::http::request::Parts;
use axum::http::{Extensions, Method, StatusCode};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};

use crate::routes::PREFIX;
use crate::{Problem, Routes};

/// What a user may do. The order is the strength: `Viewer < Member < Admin`.
///
/// A viewer reads. A member also adds and changes own downloads. An admin has settings, users and
/// everything.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// Read.
    Viewer,
    /// Read, add and change own downloads.
    Member,
    /// Settings, users, everything.
    Admin,
}

/// The way a request came in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// The Web UI.
    Web,
    /// The browser extension.
    Extension,
    /// The command line.
    Cli,
    /// A key for a program.
    Api,
    /// An AI client.
    Mcp,
    /// A schedule.
    Schedule,
    /// A satellite.
    Satellite,
}

/// Who asks. Every request has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor {
    /// The user id.
    pub user: String,
    /// What the user may do.
    pub role: Role,
    /// The way the request came in.
    pub via: Via,
}

impl Actor {
    /// The user of an engine without accounts: `local`, admin, through the Web UI.
    #[must_use]
    pub fn local() -> Self {
        Self {
            user: "local".to_string(),
            role: Role::Admin,
            via: Via::Web,
        }
    }
}

/// The actor that sign-in put into the request, or the local admin while accounts do not exist.
fn actor_of(extensions: &Extensions) -> Actor {
    extensions
        .get::<Actor>()
        .cloned()
        .unwrap_or_else(Actor::local)
}

impl<S: Send + Sync> FromRequestParts<S> for Actor {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(actor_of(&parts.extensions))
    }
}

/// May the actor do what needs `needs` on a download of `owner`?
///
/// A role that is too low is 403 `access.denied`. A download of another user is 404
/// `download.missing`, so its existence is not told; an admin reaches every download.
///
/// # Errors
/// The [`Problem`] to answer with.
pub fn may(actor: &Actor, needs: Role, owner: Option<&str>) -> Result<(), Problem> {
    if actor.role < needs {
        return Err(Problem::new(StatusCode::FORBIDDEN, "access.denied"));
    }
    match owner {
        Some(owner) if actor.role < Role::Admin && owner != actor.user => {
            Err(Problem::new(StatusCode::NOT_FOUND, "download.missing"))
        }
        _ => Ok(()),
    }
}

/// The routes of a module with the role that each of them needs, as `(method, path)` without the
/// `/api/v1` prefix. A route that is missing in `needs` does not compile into the router.
pub struct Guarded {
    /// The routes.
    pub routes: Routes,
    /// The role of every route.
    pub needs: BTreeMap<(Method, &'static str), Role>,
}

const METHODS: [&str; 8] = [
    "GET", "PUT", "POST", "DELETE", "OPTIONS", "HEAD", "PATCH", "TRACE",
];

/// Every `(method, path)` that the routes describe.
fn operations(routes: &Routes) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for (path, item) in &routes.router.get_openapi().paths.paths {
        let item = serde_json::to_value(item).expect("a path item is json");
        for method in METHODS {
            if item.get(method.to_lowercase()).is_some() {
                found.push((method.to_string(), path.clone()));
            }
        }
    }
    found
}

type Table = Arc<BTreeMap<(Method, String), Role>>;

/// A head request needs what the get request of the same path needs.
fn key(method: &Method, path: &str) -> (Method, String) {
    let method = if method == Method::HEAD {
        Method::GET
    } else {
        method.clone()
    };
    (method, path.to_string())
}

async fn check(
    axum::extract::State(table): axum::extract::State<Table>,
    path: MatchedPath,
    mut request: Request,
    next: Next,
) -> Response {
    // A route that is not in the table cannot be reached; admin is the safe answer if it is.
    let needs = table
        .get(&key(
            request.method(),
            path.as_str().trim_start_matches(PREFIX),
        ))
        .copied()
        .unwrap_or(Role::Admin);
    let actor = actor_of(request.extensions());
    match may(&actor, needs, None) {
        Ok(()) => {
            request.extensions_mut().insert(actor);
            next.run(request).await
        }
        Err(problem) => problem.into_response(),
    }
}

/// The routes with a check of the role in front of every route.
///
/// # Panics
/// With `<METHOD> <path> has no role` when a route has no entry in `needs`.
pub(crate) fn guard(all: Vec<Guarded>) -> Vec<Routes> {
    all.into_iter()
        .map(|Guarded { routes, needs }| {
            let mut table = BTreeMap::new();
            for (method, path) in operations(&routes) {
                let method = Method::from_bytes(method.as_bytes()).expect("a method");
                let role = needs
                    .iter()
                    .find(|((m, p), _)| *m == method && *p == path)
                    .map(|(_, role)| *role);
                let Some(role) = role else {
                    panic!("{method} {path} has no role");
                };
                table.insert((method, path), role);
            }
            let router = routes
                .router
                .layer(from_fn_with_state(Arc::new(table), check));
            Routes {
                module: routes.module,
                router,
            }
        })
        .collect()
}
