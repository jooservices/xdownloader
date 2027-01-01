//! The settings of the modules, called as a client calls them.
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::http::Method;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::{RwLock, broadcast, watch};
use xd_api_kit::{ApiState, assemble, compare, document};
use xd_core::control::{Events, Secret, Secrets};
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError, Registry};
use xd_platform_secrets::{KeyFileVault, MemoryVault};
use xd_runtime::Settings;
use xd_runtime::http::{Modules, modules};

use crate::common::{Answer, Fake, answer, request};

const SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "files_at_once": { "type": "integer", "minimum": 1, "maximum": 20, "default": 4 },
    "bot_token": { "type": ["string", "null"], "x-secret": true, "default": null },
    "limit": { "type": ["integer", "null"], "default": null }
  },
  "required": ["files_at_once"],
  "additionalProperties": false
}"#;

/// A module that waits for changes of its settings and counts its starts.
struct Bot {
    starts: Arc<AtomicU32>,
    seen: Arc<std::sync::Mutex<Value>>,
    needs: &'static [&'static str],
    schema: &'static str,
    id: &'static str,
    fail: bool,
}

#[async_trait]
impl Module for Bot {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: self.id,
            requires: self.needs,
            capabilities: &[],
            settings_schema: self.schema,
        }
    }

    async fn start(&self, cx: Context) -> Result<Contributions, ModuleError> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err(ModuleError("no luck".into()));
        }
        let (seen, mut settings) = (self.seen.clone(), cx.settings);
        *seen.lock().unwrap() = settings.borrow().clone();
        tokio::spawn(async move {
            while settings.changed().await.is_ok() {
                *seen.lock().unwrap() = settings.borrow().clone();
            }
        });
        Ok(Contributions::default())
    }
}

struct Rig {
    router: Router,
    starts: Arc<AtomicU32>,
    seen: Arc<std::sync::Mutex<Value>>,
    vault: Arc<MemoryVault>,
    settings: Arc<Settings>,
    pool: xd_store_kit::Pool,
    file: std::path::PathBuf,
    _dir: TempDir,
}

fn bot(starts: &Arc<AtomicU32>, seen: &Arc<std::sync::Mutex<Value>>) -> Bot {
    Bot {
        starts: starts.clone(),
        seen: seen.clone(),
        needs: &[],
        schema: SCHEMA,
        id: "bot",
        fail: false,
    }
}

async fn rig() -> Rig {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("xd.db");
    let pool = xd_store_kit::open(&file).await.unwrap();
    let starts = Arc::new(AtomicU32::new(0));
    let seen = Arc::new(std::sync::Mutex::new(Value::Null));
    let vault = Arc::new(MemoryVault::new());
    let all: Vec<Arc<dyn Module>> = vec![
        Arc::new(bot(&starts, &seen)),
        Arc::new(Bot {
            id: "broken",
            fail: true,
            needs: &["bot"],
            schema: "not json",
            ..bot(&Arc::default(), &Arc::default())
        }),
        Arc::new(Bot {
            id: "odd",
            schema: r#"{"type": 5}"#,
            ..bot(&Arc::default(), &Arc::default())
        }),
    ];
    let manifests: Vec<_> = all.iter().map(|m| m.manifest()).collect();
    let settings = Settings::open(pool.clone(), vault.clone(), &manifests).await;
    let settings = Arc::new(settings.unwrap());
    let events = Events(broadcast::channel(4).0);
    let fake = Arc::new(Fake::default());
    let (_tx, idle) = watch::channel(Value::Null);
    let cx = Context {
        events: events.clone(),
        downloads: fake.clone(),
        secrets: vault.clone(),
        files: Arc::new(crate::common::Disk { broken: false }),
        settings: idle,
    };
    let wired: Vec<Arc<dyn Module>> = all.into_iter().map(|m| settings.wire(m)).collect();
    let registry = Arc::new(RwLock::new(
        Registry::start(wired.clone(), cx.clone()).await,
    ));
    let switch = xd_runtime::modules::Modules::new(registry.clone(), wired, cx);
    let app = Arc::new(Modules::new(registry, manifests, settings.clone()).switching(switch));
    let state = ApiState {
        downloads: fake,
        pool: pool.clone(),
        events,
    };
    let (router, _) = assemble(vec![modules(app)], state);
    Rig {
        router,
        starts,
        seen,
        vault,
        settings,
        pool,
        file,
        _dir: dir,
    }
}

impl Rig {
    async fn get(&self, path: &str) -> Answer {
        let uri = format!("/api/v1{path}");
        answer(&self.router, request(Method::GET, &uri, &[], None)).await
    }

    async fn patch(&self, path: &str, if_match: Option<&str>, body: &str) -> Answer {
        let uri = format!("/api/v1{path}");
        let mut headers = vec![("content-type", "application/merge-patch+json")];
        headers.extend(if_match.map(|tag| ("if-match", tag)));
        let body = Some(bytes::Bytes::from(body.to_owned()));
        answer(&self.router, request(Method::PATCH, &uri, &headers, body)).await
    }

    fn seen(&self) -> Value {
        self.seen.lock().unwrap().clone()
    }

    /// Waits until the module sees `expected`; the module's own change ends the wait, no clock.
    async fn sees(&self, expected: &Value) {
        while &self.seen() != expected {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[tokio::test]
async fn a_value_outside_the_schema_names_the_field_and_changes_nothing() {
    let rig = rig().await;
    let before = rig.get("/modules/bot/settings").await;
    let tag = before.header("etag").to_owned();
    let wrong = rig
        .patch("/modules/bot/settings", None, r#"{"files_at_once": 99}"#)
        .await;
    let values = wrong.problem(422, "setting.invalid");
    assert_eq!(values["field"], "files_at_once");
    let after = rig.get("/modules/bot/settings").await;
    assert_eq!(after.body, before.body);
    assert_eq!(after.header("etag"), tag);
    assert_eq!(after.body["value"]["files_at_once"], 4);
    assert_eq!(rig.seen()["files_at_once"], 4);
}

#[tokio::test]
async fn the_field_is_named_for_a_wrong_type_an_unknown_name_and_a_missing_one() {
    let rig = rig().await;
    let path = "/modules/bot/settings";
    let text = rig.patch(path, None, r#"{"files_at_once": "x"}"#).await;
    assert_eq!(
        text.problem(422, "setting.invalid")["field"],
        "files_at_once"
    );
    let unknown = rig.patch(path, None, r#"{"colour": 1}"#).await;
    assert_eq!(unknown.problem(422, "setting.invalid")["field"], "");
    let loose = rig
        .patch("/modules/odd/settings", None, r#"{"colour": 1}"#)
        .await;
    assert_eq!(loose.status, 200, "{}", loose.body);
}

#[tokio::test]
async fn a_property_that_is_required_is_named_when_it_is_missing() {
    let rig = rig().await;
    let manifest = Manifest {
        id: "need",
        requires: &[],
        capabilities: &[],
        settings_schema: r#"{"required": ["name"]}"#,
    };
    let settings = Settings::open(rig.pool.clone(), rig.vault.clone(), &[manifest]).await;
    let refused = settings.unwrap().change("need", json!({}), None).await;
    let problem = refused.unwrap_err();
    assert_eq!(problem.code, "setting.invalid");
    assert_eq!(problem.values["field"], "name");
}

#[tokio::test]
async fn a_body_that_is_no_object_is_refused() {
    let rig = rig().await;
    for body in ["[1]", "7", "nonsense", ""] {
        let answer = rig.patch("/modules/bot/settings", None, body).await;
        assert_eq!(answer.problem(422, "setting.invalid")["field"], "");
    }
}

#[tokio::test]
async fn a_valid_change_reaches_the_module_without_a_restart() {
    let rig = rig().await;
    let first = rig.get("/modules/bot/settings").await;
    assert_eq!(first.header("etag"), "\"0\"");
    let done = rig
        .patch(
            "/modules/bot/settings",
            Some("\"0\""),
            r#"{"files_at_once": 7}"#,
        )
        .await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert_eq!(done.body["value"]["files_at_once"], 7);
    let wanted = json!({ "files_at_once": 7, "bot_token": null, "limit": null });
    rig.sees(&wanted).await;
    assert_eq!(rig.starts.load(Ordering::SeqCst), 1);
    let again = rig.get("/modules/bot/settings").await;
    assert_eq!(again.header("etag"), "\"1\"");
    assert_eq!(again.body["value"]["files_at_once"], 7);
    assert!(again.body["schema"]["properties"]["bot_token"]["x-secret"] == true);
}

#[tokio::test]
async fn a_patch_is_merged_and_null_returns_a_property_to_its_default() {
    let rig = rig().await;
    let path = "/modules/bot/settings";
    rig.patch(path, None, r#"{"files_at_once": 7, "limit": 5}"#)
        .await;
    let next = rig.patch(path, None, r#"{"limit": null}"#).await;
    assert_eq!(next.body["value"]["files_at_once"], 7);
    assert_eq!(next.body["value"]["limit"], Value::Null);
}

#[tokio::test]
async fn an_old_revision_is_refused_and_nothing_changes() {
    let rig = rig().await;
    let path = "/modules/bot/settings";
    rig.patch(path, Some("\"0\""), r#"{"files_at_once": 7}"#)
        .await;
    let old = rig
        .patch(path, Some("\"0\""), r#"{"files_at_once": 9}"#)
        .await;
    assert_eq!(old.problem(412, "revision.old")["current"], "1");
    assert_eq!(rig.get(path).await.body["value"]["files_at_once"], 7);
}

#[tokio::test]
async fn a_secret_is_read_as_its_reference_and_never_reaches_the_database() {
    let rig = rig().await;
    let path = "/modules/bot/settings";
    let set = rig.patch(path, None, r#"{"bot_token": "MARK"}"#).await;
    assert_eq!(set.body["value"]["bot_token"], json!({ "secret": true }));
    let read = rig.get(path).await;
    assert_eq!(read.body["value"]["bot_token"], json!({ "secret": true }));
    assert!(!read.body.to_string().contains("MARK"));
    // The module takes the change from its channel in its own task: wait until it has.
    while rig.seen()["bot_token"].is_null() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let kept = rig.seen();
    assert_eq!(kept["bot_token"], "setting/bot/bot_token");
    let stored = rig.vault.open("setting/bot/bot_token").await.unwrap();
    assert_eq!(stored.0, "MARK");
    let rows: String = rig
        .pool
        .read(|db| {
            Ok(db
                .query_row("SELECT json FROM kit_setting", [], |r| r.get(0))
                .unwrap())
        })
        .await
        .unwrap();
    assert!(!rows.contains("MARK"), "{rows}");
    let bytes: Vec<u8> = std::fs::read(&rig.file).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("MARK"));
    let wal = std::fs::read(rig.file.with_extension("db-wal")).unwrap_or_default();
    assert!(!String::from_utf8_lossy(&wal).contains("MARK"));
}

#[tokio::test]
async fn a_secret_that_is_set_to_null_is_forgotten() {
    let rig = rig().await;
    let path = "/modules/bot/settings";
    rig.patch(path, None, r#"{"bot_token": "MARK"}"#).await;
    let gone = rig.patch(path, None, r#"{"bot_token": null}"#).await;
    assert_eq!(gone.body["value"]["bot_token"], Value::Null);
    assert!(rig.vault.open("setting/bot/bot_token").await.is_err());
    let other = rig.patch(path, None, r#"{"limit": 3}"#).await;
    assert_eq!(other.body["value"]["bot_token"], Value::Null);
}

#[tokio::test]
async fn a_secret_that_is_no_text_stays_as_it_is() {
    let rig = rig().await;
    let schema = r#"{"properties": {"key": {"x-secret": true}}}"#;
    let manifest = Manifest {
        id: "loose",
        requires: &[],
        capabilities: &[],
        settings_schema: schema,
    };
    let settings = Settings::open(rig.pool.clone(), rig.vault.clone(), &[manifest]).await;
    let changed = settings
        .unwrap()
        .change("loose", json!({ "key": 5 }), None)
        .await;
    assert_eq!(changed.unwrap(), json!({ "key": { "secret": true } }));
}

struct Locked;

#[async_trait]
impl Secrets for Locked {
    async fn open(&self, _: &str) -> Result<Secret, xd_core::control::SecretError> {
        Err(xd_core::control::SecretError::Locked)
    }
    async fn put(&self, _: &str, _: Secret) -> Result<String, xd_core::control::SecretError> {
        Err(xd_core::control::SecretError::Denied)
    }
    async fn remove(&self, _: &str) -> Result<(), xd_core::control::SecretError> {
        Err(xd_core::control::SecretError::Missing)
    }
}

#[tokio::test]
async fn a_secret_store_that_refuses_is_a_problem_and_nothing_is_saved() {
    let rig = rig().await;
    let manifest = Manifest {
        id: "bot",
        requires: &[],
        capabilities: &[],
        settings_schema: SCHEMA,
    };
    let settings = Settings::open(rig.pool.clone(), Arc::new(Locked), &[manifest]).await;
    let settings = settings.unwrap();
    let put = settings
        .change("bot", json!({ "bot_token": "x" }), None)
        .await;
    assert_eq!(put.unwrap_err().code, "secrets.denied");
    let gone = settings
        .change("bot", json!({ "bot_token": null }), None)
        .await;
    assert_eq!(gone.unwrap_err().code, "secrets.missing");
    assert_eq!(settings.read("bot").await.unwrap().2, 0);
}

#[tokio::test]
async fn the_settings_survive_a_restart() {
    let rig = rig().await;
    rig.patch("/modules/bot/settings", None, r#"{"files_at_once": 7}"#)
        .await;
    let manifest = Manifest {
        id: "bot",
        requires: &[],
        capabilities: &[],
        settings_schema: SCHEMA,
    };
    let again = Settings::open(rig.pool.clone(), rig.vault.clone(), &[manifest]).await;
    let (_, value, revision) = again.unwrap().read("bot").await.unwrap();
    assert_eq!((value["files_at_once"].clone(), revision), (json!(7), 1));
}

#[tokio::test]
async fn an_unknown_module_is_404() {
    let rig = rig().await;
    rig.get("/modules/nope/settings")
        .await
        .problem(404, "module.missing");
    let change = rig.patch("/modules/nope/settings", None, "{}").await;
    change.problem(404, "module.missing");
    assert!(rig.settings.read("nope").await.is_err());
}

#[tokio::test]
async fn the_modules_are_listed_with_their_state() {
    let rig = rig().await;
    let all = rig.get("/modules").await;
    let ids: Vec<_> = all
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].clone())
        .collect();
    assert_eq!(ids, ["bot", "broken", "odd"]);
    assert_eq!(all.body[0]["state"], "running");
    assert_eq!(all.body[0]["failure"], Value::Null);
    assert_eq!(all.body[0]["enabled"], true);
    assert_eq!(all.body[1]["state"], "failed");
    assert_eq!(all.body[1]["needs"], json!(["bot"]));
    assert_eq!(all.body[1]["failure"]["code"], "module.failed");
    assert_eq!(all.body[1]["failure"]["values"]["reason"], "no luck");
}

#[tokio::test]
async fn the_routes_say_what_the_approved_file_says() {
    let rig = rig().await;
    let app = Arc::new(Modules::new(
        Arc::new(RwLock::new(Registry::default())),
        vec![],
        rig.settings.clone(),
    ));
    let code = serde_json::to_value(document(vec![modules(app)])).unwrap();
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/openapi.yaml");
    let approved: Value = serde_yaml_ng::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let report = compare(&code, &approved);
    assert!(report.is_empty(), "{}", report.join("\n"));
    let paths = code["paths"].as_object().unwrap();
    assert_eq!(paths.len(), 3);
    let patch = &approved["paths"]["/modules/{id}"]["patch"]["responses"];
    assert_eq!(patch["422"]["description"], "setting.invalid {field}");
    assert_eq!(patch["503"]["description"], "engine.not_ready {part}");
}

#[tokio::test]
async fn a_bad_body_on_the_switch_is_setting_invalid() {
    let rig = rig().await;
    let body = Some(bytes::Bytes::from(r#"{"enabled":"no"}"#.to_owned()));
    let found = answer(
        &rig.router,
        request(
            Method::PATCH,
            "/api/v1/modules/x",
            &[("content-type", "application/json")],
            body,
        ),
    )
    .await;
    assert_eq!(found.problem(422, "setting.invalid")["field"], "enabled");
}

#[tokio::test]
async fn a_database_that_fails_is_a_problem_of_the_store() {
    let rig = rig().await;
    rig.pool
        .write(|tx| Ok(tx.execute_batch("DROP TABLE kit_setting")?))
        .await
        .unwrap();
    let read = rig.get("/modules/bot/settings").await;
    read.problem(500, "store.failed");
    let change = rig
        .patch("/modules/bot/settings", None, r#"{"limit": 1}"#)
        .await;
    change.problem(500, "store.failed");
}

fn bot_manifest() -> Manifest {
    Manifest {
        id: "bot",
        requires: &[],
        capabilities: &[],
        settings_schema: SCHEMA,
    }
}

async fn seed_key_file_setting() -> (TempDir, TempDir, std::path::PathBuf, xd_store_kit::Pool) {
    let home = TempDir::new().unwrap();
    let keys = TempDir::new().unwrap();
    let key_file = keys.path().join("secrets.key");
    let pool = xd_store_kit::open(&home.path().join("engine.db"))
        .await
        .unwrap();
    let vault = Arc::new(KeyFileVault::new(home.path(), &key_file));
    let settings = Settings::open(pool.clone(), vault, &[bot_manifest()])
        .await
        .unwrap();
    settings
        .change("bot", json!({ "bot_token": "T0ken-Vq7" }), None)
        .await
        .unwrap();
    (home, keys, key_file, pool)
}

#[tokio::test]
async fn copied_home_without_key_starts_settings_and_returns_503_secrets_locked() {
    let (home, _keys, _key_file, pool) = seed_key_file_setting().await;
    drop(pool);

    // Copy home folder alone (engine.db + secrets.bin) without the key file.
    let copy = TempDir::new().unwrap();
    for entry in std::fs::read_dir(home.path()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            std::fs::copy(&path, copy.path().join(path.file_name().unwrap())).unwrap();
        }
    }
    let missing_dir = TempDir::new().unwrap();
    let missing_key = missing_dir.path().join("missing.key");
    let copy_pool = xd_store_kit::open(&copy.path().join("engine.db"))
        .await
        .unwrap();
    let copy_vault = Arc::new(KeyFileVault::new(copy.path(), &missing_key));
    let copy_settings = Settings::open(copy_pool, copy_vault, &[bot_manifest()])
        .await
        .unwrap();

    // Reading still works (engine started), changing a secret returns 503 secrets.locked.
    let (_, value, _) = copy_settings.read("bot").await.unwrap();
    assert_eq!(value["bot_token"], json!({ "secret": true }));
    let err = copy_settings
        .change("bot", json!({ "bot_token": "Next-Tok" }), None)
        .await
        .unwrap_err();
    assert_eq!(
        (err.status.as_u16(), err.code.as_ref()),
        (503, "secrets.locked")
    );
}

#[tokio::test]
async fn secret_setting_on_key_file_vault_survives_restart_and_opens_reference() {
    let (home, _keys, key_file, pool) = seed_key_file_setting().await;

    // Reopen with a new Settings and a new KeyFileVault on the same pool, home and key file.
    let reopened_vault = Arc::new(KeyFileVault::new(home.path(), &key_file));
    let reopened = Settings::open(pool, reopened_vault.clone(), &[bot_manifest()])
        .await
        .unwrap();
    let (_, value, _) = reopened.read("bot").await.unwrap();
    assert_eq!(value["bot_token"], json!({ "secret": true }));

    // A consumer using the stored credential reference opens the real value from the new vault.
    let opened = reopened_vault.open("setting/bot/bot_token").await.unwrap();
    assert_eq!(opened.0, "T0ken-Vq7");
}
