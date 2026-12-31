//! A core that remembers what it was told, and a world with a database and the real router.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::http::Method;
use http_body_util::BodyExt;
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;
use xd_api_kit::{ApiState, assemble_guarded};
use xd_core::control::{
    ControlError, Desired, Downloads, Events, Failure, New, Page, Patch, Plan, Query, Snapshot,
    State, Target,
};
use xd_core::files::Removal;
use xd_store_kit::Pool;

/// State, bytes done and failure of one download.
type Found = (State, u64, Option<Failure>);

/// The core of the test: it stores what is added, and what the test wants is told in `Fake`.
#[derive(Default)]
pub struct Fake {
    pub added: Mutex<Vec<New>>,
    pub removed: Mutex<Vec<(String, Option<Removal>)>>,
    pub states: Mutex<HashMap<String, Found>>,
    /// The answer of the next `add`; `None` adds.
    pub refuse: Mutex<Option<ControlError>>,
    pub gone: Mutex<bool>,
    pub other: Mutex<Vec<String>>,
    /// The answer of the next `remove`; `None` removes.
    pub remove_error: Mutex<Option<ControlError>>,
    /// The answer of the next `hold`; `None` holds.
    pub hold_error: Mutex<Option<ControlError>>,
}

impl Fake {
    /// Commands that this feature does not use are written down, so a test can see them.
    fn noted(&self, command: &str, id: &str) -> Result<(), ControlError> {
        self.other.lock().unwrap().push(format!("{command} {id}"));
        Ok(())
    }

    pub fn count(&self) -> usize {
        self.added.lock().unwrap().len()
    }

    pub fn set(&self, id: &str, state: State, done: u64, failure: Option<Failure>) {
        self.states
            .lock()
            .unwrap()
            .insert(id.into(), (state, done, failure));
    }
}

fn snapshot(id: &str, new: &New, found: &Found) -> Snapshot {
    Snapshot {
        id: id.into(),
        name: "f.bin".into(),
        target: Target::default(),
        request: new.request.clone(),
        desired: Desired::Running,
        state: found.0,
        hold: None,
        paused_by: None,
        done: found.1,
        size: None,
        owner: new.owner.clone(),
        by: new.by.clone(),
        group: None,
        plan: Plan::default(),
        failure: found.2.clone(),
        added_at: 0,
        revision: 1,
    }
}

#[async_trait]
impl Downloads for Fake {
    async fn add(&self, new: New) -> Result<String, ControlError> {
        if let Some(error) = self.refuse.lock().unwrap().take() {
            return Err(error);
        }
        let mut added = self.added.lock().unwrap();
        added.push(new);
        Ok(format!("dl_{}", added.len()))
    }
    async fn set(&self, id: &str, _: Desired, _: Option<u64>) -> Result<(), ControlError> {
        self.noted("set", id)
    }
    async fn hold(&self, id: &str, why: Failure) -> Result<(), ControlError> {
        if let Some(error) = self.hold_error.lock().unwrap().take() {
            return Err(error);
        }
        self.noted(&format!("hold {}", why.code), id)
    }
    async fn clear(&self, id: &str, _: &str) -> Result<(), ControlError> {
        self.noted("clear", id)
    }
    async fn patch(&self, id: &str, _: Patch, _: Option<u64>) -> Result<(), ControlError> {
        self.noted("patch", id)
    }
    async fn remove(
        &self,
        id: &str,
        files: Option<Removal>,
        _: Option<u64>,
    ) -> Result<(), ControlError> {
        self.removed.lock().unwrap().push((id.into(), files));
        match self.remove_error.lock().unwrap().take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
    async fn get(&self, id: &str) -> Option<Snapshot> {
        if *self.gone.lock().unwrap() {
            return None;
        }
        let index: usize = id.strip_prefix("dl_")?.parse().ok()?;
        let added = self.added.lock().unwrap();
        let new = added.get(index - 1)?;
        let states = self.states.lock().unwrap();
        let found = states.get(id).cloned().unwrap_or((State::Queued, 0, None));
        Some(snapshot(id, new, &found))
    }
    async fn list(&self, _: Query) -> Page {
        Page {
            items: vec![],
            next: None,
        }
    }
}

pub struct World {
    pub _dir: TempDir,
    pub pool: Pool,
    pub fake: Arc<Fake>,
    pub api: ApiState,
}

pub async fn world() -> World {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    xd_store_kit::prepare(&pool).await.unwrap();
    xd_feature_capture::prepare(&pool).await.unwrap();
    let fake = Arc::new(Fake::default());
    let (events, _) = tokio::sync::broadcast::channel(4);
    let api = ApiState {
        downloads: fake.clone(),
        pool: pool.clone(),
        events: Events(events),
    };
    World {
        _dir: dir,
        pool,
        fake,
        api,
    }
}

/// One call through `routes` with the local admin as actor; `key` is the Idempotency-Key.
pub async fn call_api(
    api: &ApiState,
    routes: xd_api_kit::Guarded,
    method: Method,
    uri: &str,
    key: Option<&str>,
    body: Option<&Value>,
) -> (u16, Value) {
    let (router, _) = assemble_guarded(vec![routes], api.clone());
    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(format!("/api/v1{uri}"));
    if let Some(key) = key {
        request = request.header("idempotency-key", key);
    }
    let body = body.map(Value::to_string).unwrap_or_default();
    let answer = router
        .oneshot(request.body(axum::body::Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = answer.status().as_u16();
    let bytes = answer.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// One call through the real router with the local admin as actor; `key` is the Idempotency-Key.
pub async fn call(
    world: &World,
    method: Method,
    uri: &str,
    key: Option<&str>,
    body: Option<&Value>,
) -> (u16, Value) {
    call_api(
        &world.api,
        xd_feature_capture::http::captures::routes(),
        method,
        uri,
        key,
        body,
    )
    .await
}

pub fn input(link: &str) -> Value {
    serde_json::json!({
        "link": link, "method": "GET", "page": "https://a.test/page", "headers": [],
        "size": null, "name": null, "private": false
    })
}
