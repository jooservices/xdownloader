//! `PUT /me/password`.

use std::sync::Arc;

use axum::Extension;
use axum::body::Bytes;
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::ToSchema;
use xd_api_kit::Problem;
use xd_core::control::Secret;

use super::session;
use crate::sessions::{Accounts, Current, Refused};

/// The old password and the new one.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    old: String,
    new: String,
}

/// Changes the password of the signed-in user and ends every other session of the user. A body
/// that is not `{ old, new }` is a weak password.
#[utoipa::path(
    put,
    path = "/me/password",
    request_body = Change,
    responses(
        (status = 204, description = "Done"),
        (status = 401, description = "session.refused, access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
        (status = 422, description = "password.weak", body = Problem),
    ),
)]
pub(super) async fn change(
    Extension(accounts): Extension<Arc<Accounts>>,
    current: Option<Extension<Current>>,
    body: Bytes,
) -> Result<StatusCode, Refused> {
    let current = session(current)?;
    let Change { old, new } = serde_json::from_slice(&body).map_err(|_| Refused::Weak)?;
    accounts
        .change_password(&current, Secret(old), Secret(new))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
