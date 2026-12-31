//! Bundles of many files: `/groups`, `/groups/{id}` and `progress`.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use xd_api_kit::{Actor, ApiState, Role, Via, assemble, compare, document};
use xd_core::control::{
    ControlError, Desired, Downloads, Events, Failure, New, Page, Patch, Plan, Query, Snapshot,
    State, Target,
};
use xd_core::files::Removal;
use xd_core::source::Request as SourceRequest;
use xd_feature_library::{groups_routes, open_group, prepare, progress};
use xd_store_kit::Pool;

#[derive(Default)]
struct StateStore {
    items: Vec<Snapshot>,
    set_calls: Vec<(String, Desired)>,
    fail_patch: Option<ControlError>,
    fail_set: Option<ControlError>,
}

/// Stateful in-memory core for testing bundle commands and pagination (2 items per page).
#[derive(Default)]
struct FakeCore {
    state: Mutex<StateStore>,
}

impl FakeCore {
    fn new(items: Vec<Snapshot>) -> Self {
        Self {
            state: Mutex::new(StateStore {
                items,
                ..StateStore::default()
            }),
        }
    }

    fn snapshot(&self, id: &str) -> Snapshot {
        self.state
            .lock()
            .unwrap()
            .items
            .iter()
            .find(|item| item.id == id)
            .cloned()
            .unwrap()
    }

    fn set_calls(&self) -> Vec<(String, Desired)> {
        self.state.lock().unwrap().set_calls.clone()
    }

    fn fail_next_patch(&self, error: ControlError) {
        self.state.lock().unwrap().fail_patch = Some(error);
    }

    fn fail_next_set(&self, error: ControlError) {
        self.state.lock().unwrap().fail_set = Some(error);
    }
}

fn apply_set(item: &mut Snapshot, desired: Desired) -> Result<(), ControlError> {
    match desired {
        Desired::Running if item.state == State::Completed => Err(ControlError::Denied {
            code: "download.completed".to_owned(),
        }),
        Desired::Running => {
            item.desired = Desired::Running;
            if matches!(item.state, State::Failed | State::Paused) {
                item.state = State::Queued;
                item.failure = None;
            }
            Ok(())
        }
        Desired::Paused => {
            item.desired = Desired::Paused;
            if matches!(item.state, State::Running | State::Queued | State::Held) {
                item.state = State::Paused;
            }
            Ok(())
        }
    }
}

#[async_trait]
impl Downloads for FakeCore {
    async fn add(&self, _new: New) -> Result<String, ControlError> {
        Err(ControlError::NotFound)
    }

    async fn set(
        &self,
        id: &str,
        desired: Desired,
        _if_revision: Option<u64>,
    ) -> Result<(), ControlError> {
        let mut guard = self.state.lock().unwrap();
        if let Some(error) = guard.fail_set.take() {
            return Err(error);
        }
        guard.set_calls.push((id.to_owned(), desired));
        let item = guard
            .items
            .iter_mut()
            .find(|entry| entry.id == id)
            .ok_or(ControlError::NotFound)?;
        apply_set(item, desired)
    }

    async fn hold(&self, _id: &str, _reason: Failure) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }

    async fn clear(&self, _id: &str, _code: &str) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }

    async fn patch(
        &self,
        id: &str,
        patch: Patch,
        _if_revision: Option<u64>,
    ) -> Result<(), ControlError> {
        let mut guard = self.state.lock().unwrap();
        if let Some(error) = guard.fail_patch.take() {
            return Err(error);
        }
        let item = guard
            .items
            .iter_mut()
            .find(|entry| entry.id == id)
            .ok_or(ControlError::NotFound)?;
        if let Some(group) = patch.group {
            item.group = group;
        }
        Ok(())
    }

    async fn remove(
        &self,
        _id: &str,
        _files: Option<Removal>,
        _if_revision: Option<u64>,
    ) -> Result<(), ControlError> {
        Err(ControlError::NotFound)
    }

    async fn get(&self, id: &str) -> Option<Snapshot> {
        self.state
            .lock()
            .unwrap()
            .items
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
    }

    async fn list(&self, query: Query) -> Page {
        let guard = self.state.lock().unwrap();
        let shown: Vec<Snapshot> = guard
            .items
            .iter()
            .filter(|entry| {
                let owner_ok = query
                    .owner
                    .as_deref()
                    .is_none_or(|owner| entry.owner == owner);
                let group_ok = query
                    .group
                    .as_deref()
                    .is_none_or(|group| entry.group.as_deref() == Some(group));
                let state_ok = query.states.is_empty() || query.states.contains(&entry.state);
                owner_ok && group_ok && state_ok
            })
            .cloned()
            .collect();
        let start: usize = query
            .after
            .as_deref()
            .and_then(|cursor| cursor.parse().ok())
            .unwrap_or(0);
        let end = (start + 2).min(shown.len());
        Page {
            items: shown[start..end].to_vec(),
            next: (end < shown.len()).then(|| end.to_string()),
        }
    }
}

fn item(
    id: &str,
    owner: &str,
    state: State,
    desired: Desired,
    done: u64,
    size: Option<u64>,
) -> Snapshot {
    Snapshot {
        id: id.to_owned(),
        name: format!("{id}.bin"),
        target: Target::default(),
        request: SourceRequest::default(),
        desired,
        state,
        hold: None,
        paused_by: None,
        done,
        size,
        owner: owner.to_owned(),
        by: "user".to_owned(),
        group: None,
        plan: Plan::default(),
        failure: (state == State::Failed).then(|| Failure::new("source.interrupted")),
        added_at: 1,
        revision: 1,
    }
}

struct Harness {
    _dir: TempDir,
    pool: Pool,
    core: Arc<FakeCore>,
    router: Router,
}

async fn harness(items: Vec<Snapshot>) -> Harness {
    let dir = TempDir::new().unwrap();
    let pool = xd_store_kit::open(&dir.path().join("groups.db"))
        .await
        .unwrap();
    prepare(&pool).await.unwrap();
    let core = Arc::new(FakeCore::new(items));
    let state = ApiState {
        downloads: core.clone(),
        pool: pool.clone(),
        events: Events(tokio::sync::broadcast::channel(4).0),
    };
    let (router, _) = assemble(vec![groups_routes()], state);
    Harness {
        _dir: dir,
        pool,
        core,
        router,
    }
}

async fn send(
    app: &Harness,
    user: &str,
    role: Role,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let bytes = body.map_or_else(Vec::new, |value| value.to_string().into_bytes());
    let mut req = Request::builder()
        .method(method)
        .uri(format!("/api/v1{uri}"))
        .header("content-type", "application/json")
        .body(Body::from(bytes))
        .unwrap();
    req.extensions_mut().insert(Actor {
        user: user.to_owned(),
        role,
        via: Via::Web,
    });
    let res = app.router.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let raw = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&raw).unwrap_or(Value::Null))
}

#[tokio::test]
async fn pausing_a_bundle_pauses_all_files_and_sums_progress_ac1() {
    let app = harness(vec![
        item(
            "dl_1",
            "local",
            State::Running,
            Desired::Running,
            400,
            Some(1000),
        ),
        item(
            "dl_2",
            "local",
            State::Running,
            Desired::Running,
            500,
            Some(2000),
        ),
        item(
            "dl_3",
            "local",
            State::Running,
            Desired::Running,
            600,
            Some(3000),
        ),
    ])
    .await;
    let (status, created) = send(
        &app,
        "local",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"name": "ISO pack", "ids": ["dl_1", "dl_2", "dl_3"]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap();
    assert_eq!(created["desired_state"], "running");
    assert_eq!(created["done"], 1500);
    assert_eq!(created["size"], 6000);
    assert_eq!(created["files"], 3);
    assert_eq!(created["failed"], 0);

    let (status, paused) = send(
        &app,
        "local",
        Role::Member,
        Method::PATCH,
        &format!("/groups/{id}"),
        Some(json!({"desired_state": "paused"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(paused["desired_state"], "paused");
    assert_eq!(paused["done"], 1500);
    assert_eq!(paused["size"], 6000);
    assert_eq!(paused["files"], 3);
    assert_eq!(paused["failed"], 0);
    for dl in ["dl_1", "dl_2", "dl_3"] {
        let snap = app.core.snapshot(dl);
        assert_eq!(snap.state, State::Paused);
        assert_eq!(snap.desired, Desired::Paused);
    }
}

#[tokio::test]
async fn a_failed_file_shows_in_the_bundle_and_resume_starts_only_it_ac2() {
    let app = harness(vec![
        item(
            "dl_1",
            "local",
            State::Completed,
            Desired::Running,
            1000,
            Some(1000),
        ),
        item(
            "dl_2",
            "local",
            State::Completed,
            Desired::Running,
            2000,
            Some(2000),
        ),
        item(
            "dl_3",
            "local",
            State::Failed,
            Desired::Running,
            350,
            Some(3000),
        ),
    ])
    .await;
    let (status, created) = send(
        &app,
        "local",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"name": "Course", "ids": ["dl_1", "dl_2", "dl_3"]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap();

    let (status, list) = send(&app, "local", Role::Viewer, Method::GET, "/groups", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list[0]["files"], 3);
    assert_eq!(list[0]["failed"], 1);
    assert_eq!(list[0]["done"], 3350);
    assert_eq!(list[0]["size"], 6000);

    let (status, resumed) = send(
        &app,
        "local",
        Role::Member,
        Method::PATCH,
        &format!("/groups/{id}"),
        Some(json!({"desired_state": "running"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resumed["failed"], 0);
    assert_eq!(resumed["files"], 3);
    assert_eq!(resumed["desired_state"], "running");
    assert_eq!(
        app.core.set_calls(),
        vec![("dl_3".to_owned(), Desired::Running)]
    );
    assert_eq!(app.core.snapshot("dl_1").state, State::Completed);
    assert_eq!(app.core.snapshot("dl_2").state, State::Completed);
    assert_eq!(app.core.snapshot("dl_3").state, State::Queued);
    assert!(app.core.snapshot("dl_3").failure.is_none());
}

#[test]
fn progress_sums_done_and_returns_none_while_a_size_is_unknown() {
    assert_eq!(progress(&[]), (0, Some(0)));
    let known = vec![
        item(
            "a",
            "local",
            State::Running,
            Desired::Running,
            100,
            Some(500),
        ),
        item(
            "b",
            "local",
            State::Completed,
            Desired::Running,
            250,
            Some(250),
        ),
    ];
    assert_eq!(progress(&known), (350, Some(750)));
    let unknown = vec![
        item(
            "a",
            "local",
            State::Running,
            Desired::Running,
            100,
            Some(500),
        ),
        item("b", "local", State::Running, Desired::Running, 50, None),
    ];
    assert_eq!(progress(&unknown), (150, None));
}

#[tokio::test]
async fn creating_renaming_and_deleting_a_bundle_keeps_the_files() {
    let app = harness(vec![
        item(
            "dl_1",
            "local",
            State::Running,
            Desired::Running,
            10,
            Some(100),
        ),
        item("dl_2", "local", State::Running, Desired::Running, 20, None),
    ])
    .await;
    let (status, empty) = send(
        &app,
        "local",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"name": "  Empty  "})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(empty["name"], "Empty");
    assert_eq!(empty["files"], 0);
    assert_eq!(empty["done"], 0);
    assert_eq!(empty["size"], 0);
    assert_eq!(empty["desired_state"], "running");

    let (status, bundle) = send(
        &app,
        "local",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"name": "Mix", "ids": ["dl_1", "dl_1", "dl_2"]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = bundle["id"].as_str().unwrap();
    assert_eq!(bundle["files"], 2);
    assert_eq!(bundle["done"], 30);
    assert!(bundle["size"].is_null());
    assert_eq!(app.core.snapshot("dl_1").group.as_deref(), Some(id));

    let (status, renamed) = send(
        &app,
        "local",
        Role::Member,
        Method::PATCH,
        &format!("/groups/{id}"),
        Some(json!({"name": "Renamed"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(renamed["name"], "Renamed");

    let (status, noop) = send(
        &app,
        "local",
        Role::Member,
        Method::PATCH,
        &format!("/groups/{id}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(noop["name"], "Renamed");

    let (status, _) = send(
        &app,
        "local",
        Role::Member,
        Method::DELETE,
        &format!("/groups/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(app.core.snapshot("dl_1").group, None);
    assert_eq!(app.core.snapshot("dl_2").group, None);
    let (_, list) = send(&app, "local", Role::Viewer, Method::GET, "/groups", None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn missing_bundles_and_invalid_inputs_return_problems() {
    let app = harness(vec![item(
        "dl_1",
        "local",
        State::Running,
        Desired::Running,
        0,
        Some(10),
    )])
    .await;
    let (status, problem) = send(
        &app,
        "local",
        Role::Member,
        Method::PATCH,
        "/groups/grp_missing",
        Some(json!({"name": "x"})),
    )
    .await;
    assert_eq!(
        (status, problem["code"].clone()),
        (StatusCode::NOT_FOUND, json!("group.missing"))
    );

    let (status, problem) = send(
        &app,
        "local",
        Role::Member,
        Method::DELETE,
        "/groups/grp_missing",
        None,
    )
    .await;
    assert_eq!(
        (status, problem["code"].clone()),
        (StatusCode::NOT_FOUND, json!("group.missing"))
    );

    let (status, problem) = send(
        &app,
        "local",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"name": "   "})),
    )
    .await;
    assert_eq!(
        (
            status,
            problem["code"].clone(),
            problem["values"]["field"].clone()
        ),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!("setting.invalid"),
            json!("name")
        )
    );

    let (status, problem) = send(
        &app,
        "local",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"extra": 1})),
    )
    .await;
    assert_eq!(
        (
            status,
            problem["code"].clone(),
            problem["values"]["field"].clone()
        ),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!("setting.invalid"),
            json!("body")
        )
    );

    let (status, problem) = send(
        &app,
        "local",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"name": "Missing dl", "ids": ["dl_gone"]})),
    )
    .await;
    assert_eq!(
        (status, problem["code"].clone()),
        (StatusCode::NOT_FOUND, json!("download.missing"))
    );

    let (_, created) = send(
        &app,
        "local",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"name": "Valid"})),
    )
    .await;
    let id = created["id"].as_str().unwrap();
    let (status, problem) = send(
        &app,
        "local",
        Role::Member,
        Method::PATCH,
        &format!("/groups/{id}"),
        Some(json!({"name": "  "})),
    )
    .await;
    assert_eq!(
        (
            status,
            problem["code"].clone(),
            problem["values"]["field"].clone()
        ),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!("setting.invalid"),
            json!("name")
        )
    );

    let (status, problem) = send(
        &app,
        "local",
        Role::Member,
        Method::PATCH,
        &format!("/groups/{id}"),
        Some(json!({"desired_state": "invalid"})),
    )
    .await;
    assert_eq!(
        (
            status,
            problem["code"].clone(),
            problem["values"]["field"].clone()
        ),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!("setting.invalid"),
            json!("body")
        )
    );
}

#[tokio::test]
async fn roles_and_ownership_are_enforced() {
    let app = harness(vec![
        item(
            "dl_a",
            "alice",
            State::Completed,
            Desired::Running,
            50,
            Some(50),
        ),
        item("dl_b", "bob", State::Paused, Desired::Paused, 10, Some(50)),
    ])
    .await;
    let (status, problem) = send(
        &app,
        "alice",
        Role::Viewer,
        Method::POST,
        "/groups",
        Some(json!({"name": "Denied"})),
    )
    .await;
    assert_eq!(
        (status, problem["code"].clone()),
        (StatusCode::FORBIDDEN, json!("access.denied"))
    );

    let (status, problem) = send(
        &app,
        "alice",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"name": "Steal", "ids": ["dl_b"]})),
    )
    .await;
    assert_eq!(
        (status, problem["code"].clone()),
        (StatusCode::NOT_FOUND, json!("download.missing"))
    );

    let (_, alice_group) = send(
        &app,
        "alice",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"name": "Alice", "ids": ["dl_a"]})),
    )
    .await;
    let (_, bob_group) = send(
        &app,
        "bob",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"name": "Bob", "ids": ["dl_b"]})),
    )
    .await;
    let bob_id = bob_group["id"].as_str().unwrap();
    assert_eq!(bob_group["desired_state"], "paused");

    let (_, alice_list) = send(&app, "alice", Role::Viewer, Method::GET, "/groups", None).await;
    assert_eq!(alice_list.as_array().unwrap().len(), 1);
    assert_eq!(alice_list[0]["id"], alice_group["id"]);

    let (status, problem) = send(
        &app,
        "alice",
        Role::Member,
        Method::PATCH,
        &format!("/groups/{bob_id}"),
        Some(json!({"name": "Nope"})),
    )
    .await;
    assert_eq!(
        (status, problem["code"].clone()),
        (StatusCode::NOT_FOUND, json!("group.missing"))
    );

    let (_, admin_list) = send(&app, "admin", Role::Admin, Method::GET, "/groups", None).await;
    assert_eq!(admin_list.as_array().unwrap().len(), 2);

    let (status, _) = send(
        &app,
        "admin",
        Role::Admin,
        Method::DELETE,
        &format!("/groups/{bob_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn store_and_core_errors_return_problems() {
    let app = harness(vec![item(
        "dl_1",
        "local",
        State::Running,
        Desired::Running,
        0,
        Some(10),
    )])
    .await;
    app.core.fail_next_patch(ControlError::NotFound);
    let (status, problem) = send(
        &app,
        "local",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"name": "Rolled back", "ids": ["dl_1"]})),
    )
    .await;
    assert_eq!(
        (status, problem["code"].clone()),
        (StatusCode::NOT_FOUND, json!("download.missing"))
    );
    let (_, list) = send(&app, "local", Role::Viewer, Method::GET, "/groups", None).await;
    assert_eq!(list, json!([]));

    let (_, created) = send(
        &app,
        "local",
        Role::Member,
        Method::POST,
        "/groups",
        Some(json!({"name": "Live", "ids": ["dl_1"]})),
    )
    .await;
    let id = created["id"].as_str().unwrap();
    app.core.fail_next_set(ControlError::NotResumable);
    let (status, problem) = send(
        &app,
        "local",
        Role::Member,
        Method::PATCH,
        &format!("/groups/{id}"),
        Some(json!({"desired_state": "paused"})),
    )
    .await;
    assert_eq!(
        (status, problem["code"].clone()),
        (StatusCode::CONFLICT, json!("download.not_resumable"))
    );

    app.pool
        .write(|tx| {
            tx.execute_batch("DROP TABLE library_group")?;
            Ok(())
        })
        .await
        .unwrap();
    for (role, method, uri, body) in [
        (Role::Viewer, Method::GET, "/groups", None),
        (Role::Admin, Method::GET, "/groups", None),
        (
            Role::Member,
            Method::POST,
            "/groups",
            Some(json!({"name": "x"})),
        ),
        (
            Role::Member,
            Method::PATCH,
            "/groups/grp_1",
            Some(json!({"name": "y"})),
        ),
        (Role::Member, Method::DELETE, "/groups/grp_1", None),
    ] {
        let (status, problem) = send(&app, "local", role, method, uri, body).await;
        assert_eq!(
            (status, problem["code"].clone()),
            (StatusCode::INTERNAL_SERVER_ERROR, json!("store.failed"))
        );
    }
}

#[test]
fn openapi_describes_the_four_group_operations() {
    let doc = serde_json::to_value(document(vec![groups_routes()])).unwrap();
    let problem = json!({
        "type": "object",
        "properties": {
            "type": {},
            "status": {"type": "integer"},
            "code": {"type": "string"},
            "values": {"type": "object", "additionalProperties": {"type": "string"}},
            "request_id": {"type": "string"}
        }
    });
    let prob_res = json!({
        "content": {
            "application/problem+json": {
                "schema": {"$ref": "#/components/schemas/Problem"}
            }
        }
    });
    let approved = json!({
        "paths": {
            "/groups": {
                "get": {
                    "responses": {
                        "200": {
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "array",
                                        "items": {"$ref": "#/components/schemas/Group"}
                                    }
                                }
                            }
                        },
                        "401": prob_res,
                        "403": prob_res
                    }
                },
                "post": {
                    "requestBody": {
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "properties": {
                                        "name": {"type": "string"},
                                        "ids": {"type": "array", "items": {"type": "string"}}
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "201": {
                            "content": {
                                "application/json": {
                                    "schema": {"$ref": "#/components/schemas/Group"}
                                }
                            }
                        },
                        "401": prob_res,
                        "403": prob_res
                    }
                }
            },
            "/groups/{id}": {
                "patch": {
                    "parameters": [
                        {"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}
                    ],
                    "requestBody": {
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "properties": {
                                        "name": {"type": "string"},
                                        "desired_state": {"type": "string", "enum": ["running", "paused"]}
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "content": {
                                "application/json": {
                                    "schema": {"$ref": "#/components/schemas/Group"}
                                }
                            }
                        },
                        "401": prob_res,
                        "403": prob_res,
                        "404": prob_res
                    }
                },
                "delete": {
                    "parameters": [
                        {"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}
                    ],
                    "responses": {
                        "204": {},
                        "401": prob_res,
                        "403": prob_res,
                        "404": prob_res
                    }
                }
            }
        },
        "components": {
            "schemas": {
                "Problem": problem,
                "Group": {
                    "type": "object",
                    "properties": {
                        "id": {"type": "string"},
                        "name": {"type": "string"},
                        "desired_state": {"type": "string", "enum": ["running", "paused"]},
                        "done": {"type": "integer", "format": "int64"},
                        "size": {"oneOf": [{"type": "integer", "format": "int64"}, {"type": "null"}]},
                        "files": {"type": "integer", "format": "int64"},
                        "failed": {"type": "integer", "format": "int64"}
                    }
                }
            }
        }
    });
    assert_eq!(compare(&doc, &approved), Vec::<String>::new());
}

#[tokio::test]
async fn open_group_stores_a_bundle_the_list_shows() {
    let app = harness(vec![]).await;
    let id = open_group(&app.pool, "local", "Batch").await.unwrap();
    assert!(id.starts_with("grp_"));
    let (status, list) = send(&app, "local", Role::Viewer, Method::GET, "/groups", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list[0]["id"], id);
    assert_eq!(list[0]["name"], "Batch");
    assert_eq!(list[0]["files"], 0);
}
