//! `POST /setup`: the first person creates the administrator, once.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::ConnectInfo;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa::openapi::schema::{ObjectBuilder, OneOfBuilder, Schema, Type};
use xd_api_kit::Problem;
use xd_core::control::{Failure, Secret};
use xd_store_kit::Pool;

use crate::domain::client::RoleName;
use crate::domain::password;
use crate::domain::setup::{self, Choice};
use crate::sessions::Accounts;
use crate::store::{self, Gate, Made};

/// A person, as the API shows them.
#[derive(Serialize, ToSchema)]
pub struct User {
    /// The id.
    pub id: String,
    /// The name they sign in with.
    pub name: String,
    /// What they may do.
    pub role: RoleName,
    /// The allowed folders. Every folder that exists at creation.
    pub roots: Vec<String>,
    /// No quota.
    #[schema(schema_with = nullable_int)]
    pub quota_bytes: Option<i64>,
    /// No speed limit.
    #[schema(schema_with = nullable_int)]
    pub bytes_per_sec: Option<i64>,
    /// The first user may delete files.
    pub may_delete_files: bool,
    /// The first user is not disabled.
    pub disabled: bool,
    /// Not seen yet.
    #[schema(schema_with = nullable_string)]
    pub last_seen_at: Option<String>,
}

/// The file of the API says `oneOf` a type and null.
fn nullable(kind: Type) -> Schema {
    OneOfBuilder::new()
        .item(ObjectBuilder::new().schema_type(kind))
        .item(ObjectBuilder::new().schema_type(Type::Null))
        .build()
        .into()
}

fn nullable_int() -> Schema {
    nullable(Type::Integer)
}

fn nullable_string() -> Schema {
    nullable(Type::String)
}

/// What the first person sends.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewUser {
    name: String,
    password: String,
    /// The code from the log, when the call is not from this computer.
    #[schema(value_type = String)]
    code: Option<String>,
}

/// Creates the administrator when no user exists.
///
/// From this computer `password` may be empty, and then sign-in from another device stays off.
/// From another device `code` must be the one in the log and `password` must be at least 10
/// characters. Called again, the answer is `setup.done`.
///
/// # Errors
/// `setup.done` when a user exists, `setup.local_only` when the caller is elsewhere and the code
/// does not allow it, `password.weak` when the password is too short, and the error of the store.
pub async fn setup(
    pool: &Pool,
    name: &str,
    password: Option<Secret>,
    from_here: bool,
    code: Option<&str>,
) -> Result<User, Problem> {
    created(create_user(pool, name, password, from_here, code, password::hash).await?)
}

async fn create_user(
    pool: &Pool,
    name: &str,
    password: Option<Secret>,
    from_here: bool,
    code: Option<&str>,
    make: fn(&Secret) -> Result<String, Failure>,
) -> Result<Option<Made>, Problem> {
    let gate = store::gate(pool, from_here, code.map(str::to_owned), setup::clock())
        .await
        .map_err(Problem::from)?;
    tell(&gate);
    ready(gate)?;
    let (secret, remote) = accepted(password, !from_here)?;
    let hash = hash_of(secret, make).await?;
    store::insert_admin(pool, name.to_string(), hash, remote)
        .await
        .map_err(Problem::from)
}

fn tell(gate: &Gate) {
    if let Gate::Closed { fresh: Some(code) } = gate {
        setup::announce(code);
    }
}

fn ready(gate: Gate) -> Result<(), Problem> {
    match gate {
        Gate::Ready => Ok(()),
        Gate::Done => Err(done()),
        Gate::Closed { .. } => Err(local_only()),
    }
}

fn accepted(password: Option<Secret>, needs_password: bool) -> Result<(Secret, bool), Problem> {
    let text = password.as_ref().map(|secret| secret.0.as_str());
    match setup::choose(text, needs_password) {
        Choice::Empty => Ok((Secret(String::new()), false)),
        Choice::Weak => Err(weak()),
        Choice::Keep => Ok((keep(password), true)),
    }
}

fn keep(password: Option<Secret>) -> Secret {
    match password {
        Some(secret) => secret,
        None => Secret(String::new()),
    }
}

async fn hash_of(
    password: Secret,
    make: fn(&Secret) -> Result<String, Failure>,
) -> Result<String, Problem> {
    match tokio::task::spawn_blocking(move || make(&password)).await {
        Ok(Ok(hash)) => Ok(hash),
        Ok(Err(failure)) => Err(Problem::from_failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            failure,
        )),
        Err(_) => Err(failed()),
    }
}

fn created(made: Option<Made>) -> Result<User, Problem> {
    match made {
        Some(made) => Ok(user_from(made)),
        None => Err(done()),
    }
}

fn user_from(made: Made) -> User {
    User {
        id: made.id,
        name: made.name,
        role: RoleName::Admin,
        roots: made.roots,
        quota_bytes: None,
        bytes_per_sec: None,
        may_delete_files: true,
        disabled: false,
        last_seen_at: None,
    }
}

/// When `flag` is `Some("1")` and no user exists, writes one setup code and the log line. A code
/// that is still valid is left as it is. Any other flag does nothing.
///
/// # Errors
/// The error of the store.
pub async fn note_remote(
    pool: &Pool,
    flag: Option<String>,
) -> Result<(), xd_store_kit::StoreError> {
    if flag.as_deref() == Some("1")
        && let Some(code) = store::publish(pool, setup::clock()).await?
    {
        setup::announce(&code);
    }
    Ok(())
}

fn done() -> Problem {
    Problem::new(StatusCode::CONFLICT, "setup.done")
}

fn local_only() -> Problem {
    Problem::new(StatusCode::FORBIDDEN, "setup.local_only")
}

fn weak() -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "password.weak")
}

fn invalid() -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "configuration.invalid")
}

fn failed() -> Problem {
    Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "store.failed")
}

/// An address on this computer, and not one a proxy claims to have forwarded.
fn from_here(parts: &Parts) -> bool {
    loopback(parts) && !forwarded(&parts.headers)
}

fn loopback(parts: &Parts) -> bool {
    parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|ConnectInfo(address)| address.ip().is_loopback())
}

fn forwarded(headers: &HeaderMap) -> bool {
    headers.contains_key("forwarded")
        || headers.contains_key("x-forwarded-for")
        || headers.contains_key("x-real-ip")
}

fn read_body(body: &[u8]) -> Result<NewUser, Problem> {
    serde_json::from_slice(body).map_err(|_| invalid())
}

fn blank(password: String) -> Option<Secret> {
    if password.is_empty() {
        None
    } else {
        Some(Secret(password))
    }
}

/// Creates the administrator. From this computer, or from another device with the code of the log.
/// A body that is not the object is `configuration.invalid`.
#[utoipa::path(
    post,
    path = "/setup",
    request_body = NewUser,
    responses(
        (status = 201, description = "Created", body = User),
        (status = 403, description = "setup.local_only", body = Problem),
        (status = 409, description = "setup.done", body = Problem),
    ),
)]
pub(super) async fn create(
    Extension(accounts): Extension<Arc<Accounts>>,
    parts: Parts,
    body: Bytes,
) -> Result<(StatusCode, Json<User>), Problem> {
    let asked = read_body(&body)?;
    let user = setup(
        &accounts.pool,
        &asked.name,
        blank(asked.password),
        from_here(&parts),
        asked.code.as_deref(),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(user)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(text: &str) -> Secret {
        Secret(text.to_string())
    }

    #[test]
    fn an_empty_password_stays_empty_and_a_long_one_is_kept() {
        let (empty, remote) = accepted(None, false).unwrap();
        assert_eq!((empty.0, remote), (String::new(), false));
        let (kept, remote) = accepted(Some(secret("mot hai ba bon")), true).unwrap();
        assert_eq!((kept.0, remote), ("mot hai ba bon".to_string(), true));
        assert_eq!(
            accepted(Some(secret("short")), false).unwrap_err().code,
            "password.weak"
        );
        assert_eq!(keep(None).0, "");
        assert_eq!(keep(Some(secret("mot hai ba bon"))).0, "mot hai ba bon");
    }

    #[test]
    fn no_winner_is_setup_done() {
        let missed = created(None).err();
        assert_eq!(
            missed.as_ref().map(|problem| problem.status),
            Some(StatusCode::CONFLICT)
        );
        assert_eq!(
            missed.as_ref().map(|problem| problem.code.as_ref()),
            Some("setup.done")
        );
    }

    #[tokio::test]
    async fn a_hash_is_returned_and_a_failure_or_a_panic_is_a_server_error() {
        let made = hash_of(secret("x"), |_| Ok("hash".to_string()))
            .await
            .unwrap();
        assert_eq!(made, "hash");
        let broken = hash_of(secret("x"), |_| Err(Failure::new("store.failed")))
            .await
            .unwrap_err();
        assert_eq!(broken.code, "store.failed");
        let panicked = hash_of(secret("x"), |_| panic!("hash")).await.unwrap_err();
        assert_eq!(panicked.code, "store.failed");
    }
}
