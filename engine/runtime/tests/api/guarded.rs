//! The routes of `common::rig` behind the guard of the local key, as the engine serves them.
use std::sync::Arc;

use axum::http::Method;
use axum::routing::get;
use axum::{Json, Router};
use bytes::Bytes;
use serde_json::json;
use tempfile::TempDir;
use xd_runtime::http::{Access, protect, write_key};

use crate::common::{Answer, Rig, answer, request, rig};

/// The port the guard believes it listens on.
pub const PORT: u16 = 17480;
/// The `Host` of a call from the Web UI.
pub const HOST: &str = "127.0.0.1:17480";
/// The `Origin` of a page of the Web UI.
pub const ORIGIN: &str = "http://127.0.0.1:17480";
/// What a client that is not the Web UI says it is.
pub const EVIL: &str = "https://evil.com";

pub struct Guarded {
    pub router: Router,
    pub access: Arc<Access>,
    /// The fake core behind the routes: what it saw is what ran.
    pub rig: Rig,
    pub key: String,
    _home: TempDir,
}

pub async fn guarded() -> Guarded {
    guarded_with(|access| access).await
}

pub async fn guarded_with(setup: impl FnOnce(Access) -> Access) -> Guarded {
    let rig = rig().await;
    let home = TempDir::new().expect("temp dir");
    let key = write_key(home.path()).expect("a key");
    let secret = key.0.clone();
    let access = Arc::new(setup(Access::new(key, PORT)));
    // `GET /health` is a ticket of its own; this stands in for it.
    let health = Router::new().route(
        "/api/v1/health",
        get(|| async { Json(json!({ "status": "ready", "version": "test" })) }),
    );
    let router = protect(rig.router.clone().merge(health), access.clone());
    Guarded {
        router,
        access,
        rig,
        key: secret,
        _home: home,
    }
}

impl Guarded {
    pub async fn call(
        &self,
        method: Method,
        uri: &str,
        headers: &[(&str, &str)],
        body: Option<Bytes>,
    ) -> Answer {
        answer(&self.router, request(method, uri, headers, body)).await
    }

    /// A GET with exactly these headers.
    pub async fn ask(&self, uri: &str, headers: &[(&str, &str)]) -> Answer {
        self.call(Method::GET, uri, headers, None).await
    }

    /// The value of `Authorization` with the right key.
    pub fn bearer(&self) -> String {
        format!("Bearer {}", self.key)
    }

    /// No route did anything: no list was read, nothing was added or removed.
    pub fn assert_no_route_ran(&self) {
        let fake = &self.rig.fake;
        assert!(fake.queries.lock().unwrap().is_empty(), "a list was read");
        assert!(fake.all.lock().unwrap().is_empty(), "a download was added");
        assert!(fake.removed.lock().unwrap().is_empty(), "one was removed");
    }
}
