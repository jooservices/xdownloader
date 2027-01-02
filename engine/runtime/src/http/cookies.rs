//! `POST /cookies`: imports a Netscape HTTP cookie file (`multipart/form-data`) and stores one
//! cookie-jar credential per site in [`Secrets`].
//!
//! Cookie values are never echoed in responses, errors, SQLite, or logs.
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{FromRequest, Request, State, multipart::Multipart};
use axum::http::StatusCode;
use axum::{Extension, Json};
use serde::Serialize;
use utoipa::ToSchema;
use xd_api_kit::{ApiState, Problem};
use xd_core::control::{Secret, Secrets};
use xd_source_http::COOKIE_REFERENCE_PREFIX;

use super::credentials::{Credential, CredentialMethod, insert_many, secret_problem};
use super::operations::new_id;
use super::wire::ProblemBody;

const MAX_COOKIE_FILE: usize = 1024 * 1024;

/// Multipart upload body for `POST /cookies`.
#[derive(Serialize, ToSchema)]
struct CookiesUpload {
    #[schema(value_type = String, format = Binary)]
    file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = String)]
    password: Option<String>,
}

fn invalid_line(line: usize) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "cookies.invalid").with("line", line)
}

/// Parses a Netscape HTTP cookie file with the parser of the source and groups the canonical
/// cookie lines by site.
///
/// # Errors
/// Returns the 1-based line number of the first invalid line (or `1` if the file has no cookies).
pub(super) fn parse_netscape(text: &str) -> Result<BTreeMap<String, Vec<String>>, usize> {
    let cookies = xd_source_http::parse_netscape(text).map_err(|error| error.line)?;
    if cookies.is_empty() {
        return Err(1);
    }
    let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for cookie in cookies {
        grouped
            .entry(cookie.domain.clone())
            .or_default()
            .push(cookie.to_line());
    }
    Ok(grouped)
}

fn is_multipart(request: &Request) -> bool {
    request
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("multipart/")
        })
}

async fn extract_cookie_file(request: Request) -> Result<String, Problem> {
    if !is_multipart(&request) {
        return Err(invalid_line(1));
    }
    let mut upload = Multipart::from_request(request, &())
        .await
        .map_err(|_| invalid_line(1))?;
    let mut raw_file = None;
    while let Some(field) = upload.next_field().await.map_err(|_| invalid_line(1))? {
        if field.name() == Some("file") {
            if raw_file.is_some() {
                return Err(invalid_line(1));
            }
            let bytes = field.bytes().await.map_err(|_| invalid_line(1))?;
            if bytes.len() > MAX_COOKIE_FILE {
                return Err(invalid_line(1));
            }
            raw_file = Some(bytes);
        }
    }
    let bytes = raw_file.ok_or_else(|| invalid_line(1))?;
    std::str::from_utf8(&bytes)
        .map(str::to_owned)
        .map_err(|_| invalid_line(1))
}

async fn rollback_secrets(secrets: &dyn Secrets, ids: &[String]) {
    for id in ids {
        let _ = secrets.remove(id).await;
    }
}

async fn store_grouped(
    api: &ApiState,
    secrets: &dyn Secrets,
    grouped: BTreeMap<String, Vec<String>>,
) -> Result<Vec<Credential>, Problem> {
    let mut stored_ids = Vec::with_capacity(grouped.len());
    let mut credentials = Vec::with_capacity(grouped.len());
    for (site, lines) in grouped {
        let id = new_id(COOKIE_REFERENCE_PREFIX);
        let payload = Secret(lines.join("\n"));
        let reference = match secrets.put(&id, payload).await {
            Ok(reference) => reference,
            Err(err) => {
                rollback_secrets(secrets, &stored_ids).await;
                return Err(secret_problem(err));
            }
        };
        stored_ids.push(reference.clone());
        credentials.push(Credential {
            id: reference,
            site,
            user: String::new(),
            method: CredentialMethod::Cookie,
        });
    }
    if let Err(err) = insert_many(&api.pool, &credentials).await {
        rollback_secrets(secrets, &stored_ids).await;
        return Err(err.into());
    }
    Ok(credentials)
}

/// Imports cookies from a Netscape HTTP cookie file and stores one credential per site.
#[utoipa::path(
    post,
    path = "/cookies",
    request_body(content = CookiesUpload, content_type = "multipart/form-data"),
    responses(
        (status = 201, description = "Created", body = Vec<Credential>),
        (status = 401, description = "access.no_key", content_type = "application/problem+json", body = ProblemBody),
        (status = 403, description = "access.denied", content_type = "application/problem+json", body = ProblemBody),
        (status = 422, description = "cookies.invalid {line}", content_type = "application/problem+json", body = ProblemBody),
        (status = 503, description = "secrets.locked, secrets.denied", content_type = "application/problem+json", body = ProblemBody),
    ),
)]
pub(super) async fn import(
    State(api): State<ApiState>,
    Extension(secrets): Extension<Arc<dyn Secrets>>,
    request: Request,
) -> Result<(StatusCode, Json<Vec<Credential>>), Problem> {
    let text = extract_cookie_file(request).await?;
    let grouped = parse_netscape(&text).map_err(invalid_line)?;
    let created = store_grouped(&api, secrets.as_ref(), grouped).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_netscape_valid_and_httponly() {
        let input = "\u{feff}# Netscape HTTP Cookie File\n\
            \n\
            .Example.COM\tTRUE\t/\tTRUE\t1798761600\tsid\ta=1\n\
            #HttpOnly_.example.com\tTRUE\t/dl\tTRUE\t0\ttok\t\n";
        let grouped = parse_netscape(input).expect("valid");
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped["example.com"].len(), 2);
        assert!(grouped["example.com"][1].starts_with("#HttpOnly_"));
    }

    #[test]
    fn test_parse_netscape_reports_first_bad_line() {
        assert_eq!(parse_netscape("# only comments\n\n"), Err(1));
        assert_eq!(parse_netscape("too\tfew\tfields\n"), Err(1));
        assert_eq!(parse_netscape("# ok\n.\tTRUE\t/\tTRUE\t0\ta\tb\n"), Err(2));
        assert_eq!(parse_netscape(".a.test\tMAYBE\t/\tTRUE\t0\ta\tb\n"), Err(1));
        assert_eq!(
            parse_netscape(".a.test\tTRUE\tnoslash\tTRUE\t0\ta\tb\n"),
            Err(1)
        );
        assert_eq!(parse_netscape(".a.test\tTRUE\t/\tNOPE\t0\ta\tb\n"), Err(1));
        assert_eq!(parse_netscape(".a.test\tTRUE\t/\tTRUE\t-5\ta\tb\n"), Err(1));
        assert_eq!(
            parse_netscape(".a.test\tTRUE\t/\tTRUE\t0\tbad=name\tv\n"),
            Err(1)
        );
        assert_eq!(parse_netscape("#HttpOnly_bad line\n"), Err(1));
    }
}
