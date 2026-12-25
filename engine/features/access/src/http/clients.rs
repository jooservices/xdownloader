//! `GET /clients`, `POST /clients` and `DELETE /clients/{id}`: the keys of programs and devices.

use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::Path;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use xd_api_kit::{Actor, Problem, Role, may};

use crate::domain::client::{Kind, RoleName, Scope};
use crate::sessions::{Accounts, Refused};
use crate::store::Client;

/// What a person sends to make a key.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewClient {
    name: String,
    kind: Kind,
    role: RoleName,
    scope: Option<Scope>,
}

/// A client as the API shows it. The key and its hash are never part of it.
#[derive(Serialize, ToSchema)]
pub(super) struct Shown {
    id: String,
    name: String,
    kind: Kind,
    role: RoleName,
    scope: Scope,
    created_at: String,
    last_used_at: Option<String>,
}

/// The new client and its key; the key is shown only here.
#[derive(Serialize, ToSchema)]
pub(super) struct Created {
    client: Shown,
    key: String,
}

/// Seconds since 1970 as RFC 3339 in UTC; empty when the moment cannot be written.
fn moment(seconds: i64) -> String {
    OffsetDateTime::from_unix_timestamp(seconds)
        .ok()
        .and_then(|at| at.format(&Rfc3339).ok())
        .unwrap_or_default()
}

fn shown(client: &Client) -> Shown {
    Shown {
        id: client.id.clone(),
        name: client.name.clone(),
        kind: Kind::read(&client.kind),
        role: RoleName::read(&client.role),
        scope: Scope::read(&client.scope),
        created_at: moment(client.created_at),
        last_used_at: client.last_used_at.map(moment),
    }
}

/// Only an admin handles keys.
fn admin(actor: &Actor) -> Result<(), Refused> {
    may(actor, Role::Admin, None).map_err(|_| Refused::Denied)
}

/// Every client.
#[utoipa::path(
    get,
    path = "/clients",
    responses(
        (status = 200, description = "Done", body = Vec<Shown>),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
    ),
)]
pub(super) async fn list(
    Extension(accounts): Extension<Arc<Accounts>>,
    actor: Actor,
) -> Result<Json<Vec<Shown>>, Refused> {
    admin(&actor)?;
    let all = accounts.clients().await?;
    Ok(Json(all.iter().map(shown).collect()))
}

/// Makes a client and its key. The key is shown once. A body that is not well formed is refused
/// with 422.
#[utoipa::path(
    post,
    path = "/clients",
    request_body = NewClient,
    responses(
        (status = 201, description = "Created", body = Created),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
        (status = 422, description = "configuration.invalid", body = Problem),
    ),
)]
pub(super) async fn create(
    Extension(accounts): Extension<Arc<Accounts>>,
    actor: Actor,
    body: Bytes,
) -> Result<(StatusCode, Json<Created>), Refused> {
    admin(&actor)?;
    let new: NewClient = serde_json::from_slice(&body).map_err(|_| Refused::Invalid)?;
    let scope = new.scope.unwrap_or(Scope::All);
    let (client, key) = accounts
        .add_client(&new.name, new.kind, new.role, scope, &actor.user)
        .await?;
    let client = shown(&client);
    Ok((StatusCode::CREATED, Json(Created { client, key })))
}

/// Deletes a client: its key is refused at once and its event streams end.
#[utoipa::path(
    delete,
    path = "/clients/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 204, description = "Done"),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
        (status = 404, description = "client.missing", body = Problem),
    ),
)]
pub(super) async fn delete(
    Extension(accounts): Extension<Arc<Accounts>>,
    actor: Actor,
    Path(id): Path<String>,
) -> Result<StatusCode, Refused> {
    admin(&actor)?;
    accounts.delete_client(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_written_in_utc_and_one_out_of_range_is_empty() {
        assert_eq!(moment(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(moment(i64::MAX), "");
    }
}
