//! What the tests share: the real routes and guard on a database in a temporary folder, a clock
//! that the test moves, start codes that the test hands out, and a core that has no downloads.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::middleware::from_fn_with_state;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{ApiState, Live, ProgressHub, Routes, assemble};
use xd_core::control::Secret;
use xd_core::control::{
    ControlError, Desired, Downloads, Events, Failure, New, Page, Patch, Query, Snapshot,
};
use xd_core::files::Removal;
use xd_feature_access::{Accounts, StartCodes, guard, hash, prepare, routes as access_routes};
use xd_store_kit::Pool;

pub const HOST: &str = "xd.test";
pub const ORIGIN: &str = "http://xd.test";
/// The start of the clock of every test: a day in 2023.
pub const START: i64 = 1_700_000_000;

/// A core with no downloads: every command finds nothing.
struct Empty;

fn gone<T>() -> Result<T, ControlError> {
    Err(ControlError::NotFound)
}

#[async_trait]
impl Downloads for Empty {
    async fn list(&self, _: Query) -> Page {
        Page::default()
    }
    async fn get(&self, _: &str) -> Option<Snapshot> {
        None
    }
    async fn remove(
        &self,
        _: &str,
        _: Option<Removal>,
        _: Option<u64>,
    ) -> Result<(), ControlError> {
        gone()
    }
    async fn add(&self, _: New) -> Result<String, ControlError> {
        gone()
    }
    async fn patch(&self, _: &str, _: Patch, _: Option<u64>) -> Result<(), ControlError> {
        gone()
    }
    async fn hold(&self, _: &str, _: Failure) -> Result<(), ControlError> {
        gone()
    }
    async fn set(&self, _: &str, _: Desired, _: Option<u64>) -> Result<(), ControlError> {
        gone()
    }
    async fn clear(&self, _: &str, _: &str) -> Result<(), ControlError> {
        gone()
    }
}

/// The start codes that the test made; a code works once.
#[derive(Default)]
pub struct Codes(Mutex<Vec<String>>);

impl Codes {
    pub fn make(&self, code: &str) {
        self.0.lock().unwrap().push(code.to_string());
    }
}

impl StartCodes for Codes {
    fn redeem(&self, code: &str) -> bool {
        let mut codes = self.0.lock().unwrap();
        let before = codes.len();
        codes.retain(|known| known != code);
        codes.len() < before
    }
}

#[utoipa::path(get, path = "/downloads", responses((status = 200, description = "Done")))]
async fn list() -> Json {
    axum::Json(json!({ "items": [] }))
}

#[utoipa::path(post, path = "/downloads", responses((status = 201, description = "Created")))]
async fn add() -> StatusCode {
    StatusCode::CREATED
}

/// Who the guard says is asking, and by which key.
#[utoipa::path(get, path = "/whoami", responses((status = 200, description = "Done")))]
async fn whoami(
    actor: xd_api_kit::Actor,
    key: Option<axum::Extension<xd_feature_access::KeyId>>,
) -> Json {
    let key = key.map(|axum::Extension(key)| key.0);
    axum::Json(json!({ "user": actor.user, "via": format!("{:?}", actor.via), "key": key }))
}

type Json = axum::Json<Value>;

pub struct App {
    pub router: Router,
    pub pool: Pool,
    pub codes: Arc<Codes>,
    clock: Arc<AtomicI64>,
    _dir: TempDir,
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Value,
}

impl Reply {
    /// The `name=value` pair of the cookie that the answer sets.
    pub fn cookie(&self) -> String {
        let line = self.headers["set-cookie"].to_str().unwrap();
        line.split(';').next().unwrap().to_string()
    }

    pub fn code(&self) -> &str {
        self.body["code"].as_str().unwrap()
    }
}

pub async fn app() -> App {
    build(|accounts| accounts).await
}

pub async fn build(more: impl FnOnce(Accounts) -> Accounts) -> App {
    let dir = TempDir::new().unwrap();
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    prepare(&pool).await.unwrap();
    xd_store_kit::prepare(&pool).await.unwrap();
    let clock = Arc::new(AtomicI64::new(START));
    let codes = Arc::new(Codes::default());
    let now = clock.clone();
    let accounts = Accounts::new(pool.clone(), codes.clone())
        .with_clock(Arc::new(move || now.load(Ordering::SeqCst)));
    let accounts = Arc::new(more(accounts));
    let (sender, _) = tokio::sync::broadcast::channel(4);
    let state = ApiState {
        downloads: Arc::new(Empty),
        pool: pool.clone(),
        events: Events(sender),
    };
    let downloads = Routes {
        module: "downloads",
        router: OpenApiRouter::new()
            .routes(routes!(list, add))
            .routes(routes!(whoami)),
    };
    let live = Live::new(Arc::new(ProgressHub::new()));
    let all = vec![access_routes(accounts.clone()), downloads, live.routes()];
    let (router, _) = assemble(all, state);
    let router = router.layer(from_fn_with_state(accounts, guard));
    App {
        router,
        pool,
        codes,
        clock,
        _dir: dir,
    }
}

impl App {
    /// Moves the clock forward.
    pub fn later(&self, seconds: i64) {
        self.clock.fetch_add(seconds, Ordering::SeqCst);
    }

    pub async fn user(&self, id: &str, name: &str, password: &str, role: &str) {
        let hashed = hash(&Secret(password.to_string())).unwrap();
        let (id, name, role) = (id.to_string(), name.to_string(), role.to_string());
        self.pool
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO access_user(id, name, password_hash, role) VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![id, name, hashed, role],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    /// How many sessions are stored.
    pub async fn sessions(&self) -> i64 {
        self.pool
            .read(|db| Ok(db.query_row("SELECT COUNT(*) FROM access_session", [], |r| r.get(0))?))
            .await
            .unwrap()
    }

    pub async fn call(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Reply {
        self.call_from(method, path, headers, body, None).await
    }

    pub async fn call_from(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&Value>,
        from: Option<SocketAddr>,
    ) -> Reply {
        let mut request = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
        let mut request = request.body(body).unwrap();
        if let Some(address) = from {
            request.extensions_mut().insert(ConnectInfo(address));
        }
        let answer = self.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = answer.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        Reply {
            status: parts.status,
            headers: parts.headers,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        }
    }

    /// A call that is not read to its end: the answer and its open body.
    pub async fn open(&self, path: &str, headers: &[(&str, &str)]) -> axum::response::Response {
        let mut request = Request::builder().method(Method::GET).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(Body::empty()).unwrap();
        self.router.clone().oneshot(request).await.unwrap()
    }

    /// A call with a key, as a program makes it: no `Origin`, no cookie.
    pub async fn with_key(
        &self,
        method: Method,
        path: &str,
        key: &str,
        body: Option<&Value>,
    ) -> Reply {
        let bearer = format!("Bearer {key}");
        let headers = [("host", HOST), ("authorization", bearer.as_str())];
        self.call(method, path, &headers, body).await
    }

    /// `POST /api/v1/sessions` with a name and a password.
    pub async fn sign_in(&self, user: &str, password: &str) -> Reply {
        let body = json!({ "user": user, "password": password });
        self.call(
            Method::POST,
            "/api/v1/sessions",
            &[("host", HOST)],
            Some(&body),
        )
        .await
    }

    /// `GET /api/v1/downloads` with the cookie.
    pub async fn read(&self, cookie: &str) -> Reply {
        self.read_path("/api/v1/downloads", cookie).await
    }

    /// `GET` of a path with the cookie.
    pub async fn read_path(&self, path: &str, cookie: &str) -> Reply {
        self.call(
            Method::GET,
            path,
            &[("host", HOST), ("cookie", cookie)],
            None,
        )
        .await
    }

    /// A change with the cookie and an equal `Origin`.
    pub async fn change(
        &self,
        method: Method,
        path: &str,
        cookie: &str,
        body: Option<&Value>,
    ) -> Reply {
        let headers = [("host", HOST), ("origin", ORIGIN), ("cookie", cookie)];
        self.call(method, path, &headers, body).await
    }
}
