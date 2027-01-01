//! `/credentials` and `/credentials/{id}`: save, list and remove site credentials through the
//! [`Secrets`] trait.
//!
//! Passwords and cookies never enter SQLite, responses, errors or logs: only the metadata (`id`,
//! `site`, `user`, `method`) is kept in `credentials_item`, while the secret value lives in the
//! configured [`Secrets`] store under the returned `id`.
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::{Extension, Json};
use bytes::Bytes;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{ApiState, Guarded, Problem, Role, Routes};
use xd_core::control::{Secret, SecretError, Secrets};
use xd_store_kit::{Migration, Pool, StoreError, migrate};

use super::operations::{new_id, now_ms};
use super::problem::invalid;
use super::support::parse;
use super::wire::ProblemBody;

const MODULE: &str = "credentials";

const MIGRATIONS: [Migration; 1] = [Migration {
    module: MODULE,
    version: 1,
    sql: "CREATE TABLE credentials_item(\
          id TEXT PRIMARY KEY, \
          site TEXT NOT NULL, \
          user TEXT NOT NULL, \
          method TEXT NOT NULL, \
          created_at INTEGER NOT NULL)",
}];

/// Authentication method of a stored credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum CredentialMethod {
    /// Choose the best method supported by the server.
    Auto,
    /// HTTP Basic authentication.
    Basic,
    /// HTTP Digest authentication.
    Digest,
    /// NTLM authentication.
    Ntlm,
    /// Kerberos / Negotiate authentication.
    Kerberos,
    /// Cookie jar for a site.
    Cookie,
}

impl CredentialMethod {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Basic => "basic",
            Self::Digest => "digest",
            Self::Ntlm => "ntlm",
            Self::Kerberos => "kerberos",
            Self::Cookie => "cookie",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Self::Auto),
            "basic" => Some(Self::Basic),
            "digest" => Some(Self::Digest),
            "ntlm" => Some(Self::Ntlm),
            "kerberos" => Some(Self::Kerberos),
            "cookie" => Some(Self::Cookie),
            _ => None,
        }
    }
}

/// Stored credential metadata as clients read it; never includes a password or cookie value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[schema(as = Credential)]
pub struct Credential {
    /// Identifier and secret store reference.
    pub id: String,
    /// Host or site pattern the credential belongs to.
    pub site: String,
    /// Account name (empty for cookie jars).
    pub user: String,
    /// Authentication method.
    pub method: CredentialMethod,
}

/// Input sent to `POST /credentials`.
#[derive(Deserialize, ToSchema)]
#[schema(as = CredentialInput)]
#[serde(deny_unknown_fields)]
pub struct CredentialInput {
    /// Host or site pattern.
    pub site: String,
    /// Account name.
    pub user: String,
    /// Secret password; stored only in [`Secrets`], never echoed or logged.
    pub password: String,
    /// Authentication method.
    pub method: CredentialMethod,
}

impl fmt::Debug for CredentialInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialInput")
            .field("site", &self.site)
            .field("user", &self.user)
            .field("password", &"***")
            .field("method", &self.method)
            .finish()
    }
}

/// Translates a [`SecretError`] into the documented `503` [`Problem`].
pub(super) fn secret_problem(error: SecretError) -> Problem {
    let code = match error {
        SecretError::Locked => "secrets.locked",
        SecretError::Denied => "secrets.denied",
        SecretError::Missing => "secrets.missing",
    };
    Problem::new(StatusCode::SERVICE_UNAVAILABLE, code)
}

fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "credential.missing")
}

/// Runs the migrations of the credentials metadata table.
///
/// # Errors
/// Returns any error reported by SQLite or the migration check.
pub async fn prepare(pool: &Pool) -> Result<(), StoreError> {
    migrate(pool, MODULE, &MIGRATIONS).await.map(|_| ())
}

/// Guarded `/credentials`, `/credentials/{id}` and `/cookies` routes (admin role required).
#[must_use]
pub fn routes(secrets: Arc<dyn Secrets>) -> Vec<Routes> {
    let router = OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(remove))
        .routes(routes!(super::cookies::import))
        .layer(Extension(secrets));
    xd_api_kit::guard(vec![Guarded {
        routes: Routes {
            module: MODULE,
            router,
        },
        needs: BTreeMap::from([
            ((Method::GET, "/credentials"), Role::Admin),
            ((Method::POST, "/credentials"), Role::Admin),
            ((Method::DELETE, "/credentials/{id}"), Role::Admin),
            ((Method::POST, "/cookies"), Role::Admin),
        ]),
    }])
}

/// Prepares the metadata table and returns the guarded credential and cookie routes.
///
/// # Errors
/// Returns any store error while creating the metadata table.
pub async fn mount(pool: &Pool, secrets: Arc<dyn Secrets>) -> Result<Vec<Routes>, StoreError> {
    prepare(pool).await?;
    Ok(routes(secrets))
}

pub(super) async fn insert_many(pool: &Pool, items: &[Credential]) -> Result<(), StoreError> {
    let rows: Vec<(String, String, String, &'static str)> = items
        .iter()
        .map(|item| {
            (
                item.id.clone(),
                item.site.clone(),
                item.user.clone(),
                item.method.as_str(),
            )
        })
        .collect();
    let created_at = now_ms();
    pool.write(move |tx| {
        for (id, site, user, method) in rows {
            tx.execute(
                "INSERT INTO credentials_item(id, site, user, method, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, site, user, method, created_at],
            )?;
        }
        Ok(())
    })
    .await
}

async fn list_rows(pool: &Pool) -> Result<Vec<Credential>, StoreError> {
    pool.read(|db| {
        let mut stmt = db.prepare(
            "SELECT id, site, user, method FROM credentials_item ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for entry in rows {
            let (id, site, user, raw_method) = entry?;
            let method = CredentialMethod::parse(&raw_method)
                .ok_or_else(|| StoreError::Damaged(format!("credential method: {raw_method}")))?;
            out.push(Credential {
                id,
                site,
                user,
                method,
            });
        }
        Ok(out)
    })
    .await
}

async fn exists(pool: &Pool, id: &str) -> Result<bool, StoreError> {
    let id = id.to_owned();
    pool.read(move |db| {
        let found: Option<i64> = db
            .query_row(
                "SELECT 1 FROM credentials_item WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    })
    .await
}

async fn delete_row(pool: &Pool, id: &str) -> Result<(), StoreError> {
    let id = id.to_owned();
    pool.write(move |tx| {
        tx.execute("DELETE FROM credentials_item WHERE id = ?1", params![id])?;
        Ok(())
    })
    .await
}

/// Lists saved credentials. Never returns passwords.
#[utoipa::path(
    get,
    path = "/credentials",
    responses(
        (status = 200, description = "Done", body = Vec<Credential>),
        (status = 401, description = "access.no_key", content_type = "application/problem+json", body = ProblemBody),
        (status = 403, description = "access.denied", content_type = "application/problem+json", body = ProblemBody),
    ),
)]
pub(super) async fn list(State(api): State<ApiState>) -> Result<Json<Vec<Credential>>, Problem> {
    Ok(Json(list_rows(&api.pool).await?))
}

/// Saves a credential in the secret store and returns only its metadata and id.
#[utoipa::path(
    post,
    path = "/credentials",
    request_body = CredentialInput,
    responses(
        (status = 201, description = "Created", body = Credential),
        (status = 401, description = "access.no_key", content_type = "application/problem+json", body = ProblemBody),
        (status = 403, description = "access.denied", content_type = "application/problem+json", body = ProblemBody),
        (status = 503, description = "secrets.locked, secrets.denied", content_type = "application/problem+json", body = ProblemBody),
    ),
)]
pub(super) async fn create(
    State(api): State<ApiState>,
    Extension(secrets): Extension<Arc<dyn Secrets>>,
    body: Bytes,
) -> Result<(StatusCode, Json<Credential>), Problem> {
    let input: CredentialInput = parse(&body)?;
    let site = input.site.trim().to_owned();
    if site.is_empty() {
        return Err(invalid());
    }
    let id = new_id("cr_");
    let reference = secrets
        .put(&id, Secret(input.password))
        .await
        .map_err(secret_problem)?;
    let credential = Credential {
        id: reference.clone(),
        site,
        user: input.user,
        method: input.method,
    };
    if let Err(err) = insert_many(&api.pool, std::slice::from_ref(&credential)).await {
        let _ = secrets.remove(&reference).await;
        return Err(err.into());
    }
    Ok((StatusCode::CREATED, Json(credential)))
}

/// Removes a saved credential and its secret.
#[utoipa::path(
    delete,
    path = "/credentials/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 204, description = "Done"),
        (status = 401, description = "access.no_key", content_type = "application/problem+json", body = ProblemBody),
        (status = 403, description = "access.denied", content_type = "application/problem+json", body = ProblemBody),
        (status = 404, description = "credential.missing", content_type = "application/problem+json", body = ProblemBody),
    ),
)]
pub(super) async fn remove(
    State(api): State<ApiState>,
    Extension(secrets): Extension<Arc<dyn Secrets>>,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    if !exists(&api.pool, &id).await? {
        return Err(missing());
    }
    match secrets.remove(&id).await {
        Ok(()) | Err(SecretError::Missing) => {}
        Err(err) => return Err(secret_problem(err)),
    }
    delete_row(&api.pool, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_credential_input_debug_hides_password() {
        let input = CredentialInput {
            site: "sftp.example.test".to_owned(),
            user: "alice".to_owned(),
            password: "VerySecretPassword123".to_owned(),
            method: CredentialMethod::Auto,
        };
        let rendered = format!("{input:?}");
        assert!(!rendered.contains("VerySecretPassword123"));
        assert!(rendered.contains("***"));
    }

    #[test]
    fn test_method_round_trip_covers_every_variant() {
        let all = [
            CredentialMethod::Auto,
            CredentialMethod::Basic,
            CredentialMethod::Digest,
            CredentialMethod::Ntlm,
            CredentialMethod::Kerberos,
            CredentialMethod::Cookie,
        ];
        for method in all {
            assert_eq!(CredentialMethod::parse(method.as_str()), Some(method));
        }
        assert_eq!(CredentialMethod::parse("other"), None);
    }

    #[test]
    fn test_secret_problem_maps_all_variants() {
        for (err, code) in [
            (SecretError::Locked, "secrets.locked"),
            (SecretError::Denied, "secrets.denied"),
            (SecretError::Missing, "secrets.missing"),
        ] {
            let problem = secret_problem(err);
            assert_eq!(
                (problem.status.as_u16(), problem.code.as_ref()),
                (503, code)
            );
        }
    }
}
