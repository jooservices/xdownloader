//! The settings of the modules: one JSON per module in `kit_setting`, checked against the JSON
//! Schema of the module, saved, and sent to the module through its watch channel without a restart.
//!
//! A property with `"x-secret": true` never reaches the database: its value goes to the secret
//! store and the JSON keeps the reference. Reading shows such a property as `{ "secret": true }`.
use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use axum::http::StatusCode;
use jsonschema::error::ValidationErrorKind;
use jsonschema::{ValidationError, Validator};
use rusqlite::{OptionalExtension, params};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, watch};
use xd_api_kit::Problem;
use xd_core::control::{Secret, SecretError, Secrets};
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError};
use xd_store_kit::{Pool, StoreError};

const CREATE: &str =
    "CREATE TABLE IF NOT EXISTS kit_setting(module TEXT PRIMARY KEY, revision INTEGER, json TEXT)";

/// What one module keeps: its schema, the check built from it and the channel to the module.
struct Kit {
    schema: Value,
    validator: Validator,
    sender: watch::Sender<Value>,
}

/// The settings of all modules.
pub struct Settings {
    pool: Pool,
    secrets: Arc<dyn Secrets>,
    kits: BTreeMap<&'static str, Kit>,
    /// One change at a time, so the revision that was checked is the one that is replaced.
    busy: Mutex<()>,
}

/// A schema that cannot be read or compiled is the empty schema: everything is allowed.
fn compile(text: &str) -> (Value, Validator) {
    let found = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|schema| Some((jsonschema::validator_for(&schema).ok()?, schema)));
    let (validator, schema) = found.unwrap_or_else(|| {
        let schema = json!({});
        (empty_validator(&schema), schema)
    });
    (schema, validator)
}

fn empty_validator(schema: &Value) -> Validator {
    jsonschema::validator_for(schema).expect("the empty schema is valid")
}

/// The `default` of every property of the schema.
fn defaults(schema: &Value) -> Map<String, Value> {
    let properties = schema["properties"].as_object().into_iter().flatten();
    properties
        .filter_map(|(name, property)| Some((name.clone(), property.get("default")?.clone())))
        .collect()
}

/// The names of the properties that hold a secret.
fn secret_names(schema: &Value) -> Vec<String> {
    let properties = schema["properties"].as_object().into_iter().flatten();
    properties
        .filter(|(_, property)| property["x-secret"] == Value::Bool(true))
        .map(|(name, _)| name.clone())
        .collect()
}

/// JSON Merge Patch (RFC 7386): an object is merged key by key, `null` takes a key away, every
/// other value replaces.
fn merge(target: Value, patch: &Value) -> Value {
    let Value::Object(changes) = patch else {
        return patch.clone();
    };
    let mut out = match target {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    for (key, change) in changes {
        let old = out.remove(key).unwrap_or(Value::Null);
        if !change.is_null() {
            out.insert(key.clone(), merge(old, change));
        }
    }
    Value::Object(out)
}

/// The name of the property that the schema refused.
fn field(error: &ValidationError<'_>) -> String {
    if let ValidationErrorKind::Required { property } = error.kind() {
        return property.as_str().unwrap_or_default().to_owned();
    }
    let path = error.instance_path().as_str();
    path.trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn invalid(error: &ValidationError<'_>) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "setting.invalid").with("field", field(error))
}

fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "module.missing")
}

fn secret_problem(error: SecretError) -> Problem {
    let code = match error {
        SecretError::Locked => "secrets.locked",
        SecretError::Missing => "secrets.missing",
        SecretError::Denied => "secrets.denied",
    };
    Problem::new(StatusCode::SERVICE_UNAVAILABLE, code)
}

/// The name under which a secret setting is kept in the secret store.
fn reference(module: &str, name: &str) -> String {
    format!("setting/{module}/{name}")
}

/// What `GET` shows: every secret that is set is `{ "secret": true }`.
fn hidden(schema: &Value, mut value: Value) -> Value {
    for name in secret_names(schema) {
        if let Some(slot) = value.get_mut(&name).filter(|slot| !slot.is_null()) {
            *slot = json!({ "secret": true });
        }
    }
    value
}

impl Settings {
    /// Creates the table when it is missing and reads the stored value of every module. Each
    /// module is then given its channel by [`wire`](Self::wire).
    ///
    /// # Errors
    /// The error of the store.
    pub async fn open(
        pool: Pool,
        secrets: Arc<dyn Secrets>,
        manifests: &[Manifest],
    ) -> Result<Self, StoreError> {
        pool.write(|tx| Ok(tx.execute_batch(CREATE)?)).await?;
        let mut kits = BTreeMap::new();
        for manifest in manifests {
            let (schema, validator) = compile(manifest.settings_schema);
            let (_, value) = Self::stored(&pool, manifest.id, &schema).await?;
            let (sender, _) = watch::channel(value);
            kits.insert(
                manifest.id,
                Kit {
                    schema,
                    validator,
                    sender,
                },
            );
        }
        Ok(Self {
            pool,
            secrets,
            kits,
            busy: Mutex::new(()),
        })
    }

    /// The revision and the value as saved, with the defaults of the schema for what is missing.
    async fn stored(pool: &Pool, module: &str, schema: &Value) -> Result<(u64, Value), StoreError> {
        let name = module.to_owned();
        let row = pool
            .read(move |db| {
                let sql = "SELECT revision, json FROM kit_setting WHERE module = ?1";
                Ok(db
                    .query_row(sql, params![name], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                    })
                    .optional()?)
            })
            .await?;
        let (revision, text) = row.unwrap_or_default();
        let revision = u64::try_from(revision).unwrap_or_default();
        let saved = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null);
        let mut value = defaults(schema);
        value.extend(saved.as_object().cloned().unwrap_or_default());
        Ok((revision, Value::Object(value)))
    }

    /// `module` with the channel of its own settings in its context.
    ///
    /// # Panics
    /// When the manifest of `module` was not given to [`open`](Self::open).
    #[must_use]
    pub fn wire(&self, module: Arc<dyn Module>) -> Arc<dyn Module> {
        let settings = self.kits[module.manifest().id].sender.subscribe();
        Arc::new(Wired { module, settings })
    }

    /// The schema, the value (secrets hidden) and the revision of a module.
    ///
    /// # Errors
    /// 404 `module.missing`, or the error of the store.
    pub async fn read(&self, module: &str) -> Result<(Value, Value, u64), Problem> {
        let kit = self.kits.get(module).ok_or_else(missing)?;
        let (revision, value) = Self::stored(&self.pool, module, &kit.schema).await?;
        Ok((kit.schema.clone(), hidden(&kit.schema, value), revision))
    }

    /// Changes the settings of a module with a merge patch (a JSON object) and tells the module. Nothing changes
    /// when the new value is outside the schema or `if_revision` is not the revision that exists.
    ///
    /// # Errors
    /// 404 `module.missing`; 412 `revision.old`; 422 `setting.invalid` with the `field`; the
    /// error of the secret store or of the database.
    pub async fn change(
        &self,
        module: &str,
        patch: Value,
        if_revision: Option<u64>,
    ) -> Result<Value, Problem> {
        let kit = self.kits.get(module).ok_or_else(missing)?;
        if !patch.is_object() {
            return Err(
                Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "setting.invalid").with("field", ""),
            );
        }
        let _one_at_a_time = self.busy.lock().await;
        let (revision, now) = Self::stored(&self.pool, module, &kit.schema).await?;
        if if_revision.is_some_and(|read| read != revision) {
            return Err(
                Problem::new(StatusCode::PRECONDITION_FAILED, "revision.old")
                    .with("current", revision),
            );
        }
        let merged = merge(now, &patch);
        let all = Value::Object(
            defaults(&kit.schema)
                .into_iter()
                .chain(object(&merged))
                .collect(),
        );
        kit.validator.validate(&all).map_err(|e| invalid(&e))?;
        let kept = self.keep_secrets(module, kit, &patch, all).await?;
        self.save(module, revision + 1, &kept).await?;
        kit.sender.send_replace(kept.clone());
        Ok(hidden(&kit.schema, kept))
    }

    /// Puts the secrets of a patch into the secret store and puts their references in place of them.
    async fn keep_secrets(
        &self,
        module: &str,
        kit: &Kit,
        patch: &Value,
        mut value: Value,
    ) -> Result<Value, Problem> {
        for name in secret_names(&kit.schema) {
            let Some(given) = patch.get(&name) else {
                continue;
            };
            let at = reference(module, &name);
            match given {
                Value::String(text) => {
                    self.secrets
                        .put(&at, Secret(text.clone()))
                        .await
                        .map_err(secret_problem)?;
                    value[&name] = Value::String(at);
                }
                Value::Null => self.secrets.remove(&at).await.map_err(secret_problem)?,
                _ => {}
            }
        }
        Ok(value)
    }

    async fn save(&self, module: &str, revision: u64, value: &Value) -> Result<(), StoreError> {
        let (module, text) = (module.to_owned(), value.to_string());
        self.pool
            .write(move |tx| {
                let sql = "INSERT INTO kit_setting(module, revision, json) VALUES (?1, ?2, ?3) \
                    ON CONFLICT(module) DO UPDATE SET revision = ?2, json = ?3";
                tx.execute(
                    sql,
                    params![module, i64::try_from(revision).unwrap_or(i64::MAX), text],
                )?;
                Ok(())
            })
            .await
    }
}

fn object(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

/// A module that sees the settings of its own id instead of the empty channel of the context.
struct Wired {
    module: Arc<dyn Module>,
    settings: watch::Receiver<Value>,
}

#[async_trait]
impl Module for Wired {
    fn manifest(&self) -> Manifest {
        self.module.manifest()
    }

    async fn start(&self, cx: Context) -> Result<Contributions, ModuleError> {
        let settings = self.settings.clone();
        self.module.start(Context { settings, ..cx }).await
    }

    async fn stop(&self) {
        self.module.stop().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_replaces_what_is_no_object_and_merges_what_is() {
        let merged = merge(json!(5), &json!({ "a": { "b": 1 }, "c": null }));
        assert_eq!(merged, json!({ "a": { "b": 1 } }));
        let deeper = merge(
            json!({ "a": { "b": 1, "d": 2 } }),
            &json!({ "a": { "b": null } }),
        );
        assert_eq!(deeper, json!({ "a": { "d": 2 } }));
        assert_eq!(merge(json!({ "a": 1 }), &json!(7)), json!(7));
    }

    #[test]
    fn every_error_of_the_secret_store_has_its_code() {
        let all = [
            (SecretError::Locked, "secrets.locked"),
            (SecretError::Missing, "secrets.missing"),
            (SecretError::Denied, "secrets.denied"),
        ];
        for (error, code) in all {
            let problem = secret_problem(error);
            assert_eq!(
                (problem.status.as_u16(), problem.code.as_ref()),
                (503, code)
            );
        }
    }
}
