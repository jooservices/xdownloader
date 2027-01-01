//! `POST /resolutions` and `GET /resolutions/{id}`: turn a page into a list of files.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;
use axum::extract::Path;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, LOCATION, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use xd_api_kit::{Guarded, Problem, Role, Routes};
use xd_core::source::{Purpose, Request};

use crate::app::resolve::{
    MAX_HTML_BYTES, PreviewError, Resolution, Resolutions, failure_of, with_html, with_javascript,
};
use crate::domain::input::Header;
use crate::domain::link::well_formed;

/// Request body of `POST /resolutions`.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolutionInput {
    /// Page links to resolve.
    pub links: Vec<String>,
    /// Optional request headers.
    #[schema(nullable = false)]
    pub headers: Option<Vec<Header>>,
    /// Optional credential id.
    #[schema(nullable = false)]
    pub credential: Option<String>,
    /// The page as the browser has it. When present, `links` holds exactly one link, the address
    /// of that page: the engine reads the files from this HTML (the link is its base) and does not
    /// fetch the page. At most 5 MB.
    #[schema(nullable = false)]
    pub html: Option<String>,
    /// Run the scripts of the page before its links are read. Only for a page that the engine
    /// loads itself: with `html` it is `link.invalid` (`field` = `javascript`). Without a browser
    /// on the computer of the engine the answer is `crawl.browser_missing`.
    #[schema(nullable = false)]
    pub javascript: Option<bool>,
}

/// The largest request body: the page limit plus room for the JSON escapes around it.
const BODY_LIMIT: usize = 2 * MAX_HTML_BYTES + 64 * 1024;

fn invalid() -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "link.invalid")
}

fn browser_missing() -> Problem {
    Problem::new(StatusCode::CONFLICT, "crawl.browser_missing")
}

fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "resolution.missing")
}

fn entry_missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "resolution.entry_missing")
}

fn not_image() -> Problem {
    Problem::new(StatusCode::CONFLICT, "resolution.not_image")
}

fn preview_too_large() -> Problem {
    Problem::new(StatusCode::PAYLOAD_TOO_LARGE, "preview.too_large")
}

fn preview_problem(error: PreviewError) -> Problem {
    match error {
        PreviewError::MissingResolution => missing(),
        PreviewError::MissingEntry => entry_missing(),
        PreviewError::NotImage => not_image(),
        PreviewError::TooLarge => preview_too_large(),
        PreviewError::Upstream(source) => {
            Problem::from_failure(StatusCode::BAD_GATEWAY, failure_of(source))
        }
    }
}

fn too_large() -> Problem {
    Problem::new(StatusCode::PAYLOAD_TOO_LARGE, "html.too_large")
}

/// A body over [`BODY_LIMIT`] is refused by the framework as plain text; it gets the same code.
async fn coded_limit(response: Response) -> Response {
    let plain = response
        .headers()
        .get(CONTENT_TYPE)
        .is_none_or(|kind| !kind.as_bytes().starts_with(b"application/problem+json"));
    if response.status() == StatusCode::PAYLOAD_TOO_LARGE && plain {
        return too_large().into_response();
    }
    response
}

/// The javascript resolver of the engine exists only when the browser was found at the start.
const JAVASCRIPT_RESOLVER: &str = "javascript";

fn parse(body: &[u8], resolutions: &Resolutions) -> Result<Vec<Request>, Problem> {
    let input: ResolutionInput = serde_json::from_slice(body).map_err(|_| invalid())?;
    let javascript = input.javascript == Some(true);
    if javascript && input.html.is_some() {
        return Err(invalid().with("field", "javascript"));
    }
    if input
        .html
        .as_ref()
        .is_some_and(|html| html.len() > MAX_HTML_BYTES)
    {
        return Err(too_large());
    }
    if input.links.is_empty() || (input.html.is_some() && input.links.len() != 1) {
        return Err(invalid().with("field", "links"));
    }
    if let Some(index) = input.links.iter().position(|link| !well_formed(link)) {
        return Err(invalid().with("index", index));
    }
    if javascript && !resolutions.has(JAVASCRIPT_RESOLVER) {
        return Err(browser_missing());
    }
    let headers: Vec<(String, String)> = input
        .headers
        .unwrap_or_default()
        .into_iter()
        .map(|header| (header.name, header.value))
        .collect();
    let credential = input.credential;
    let html = input.html;
    Ok(input
        .links
        .into_iter()
        .map(|link| {
            let request = Request {
                link,
                headers: headers.clone(),
                credential: credential.clone(),
                purpose: Purpose::User,
                ..Request::default()
            };
            match &html {
                Some(html) => with_html(request, html),
                None if javascript => with_javascript(request),
                None => request,
            }
        })
        .collect())
}

/// Starts resolving one or more page links into a list of files.
#[utoipa::path(
    post,
    path = "/resolutions",
    request_body = ResolutionInput,
    responses(
        (status = 202, description = "Accepted, still running", body = Resolution),
        (status = 409, description = "crawl.browser_missing", body = Problem),
        (status = 413, description = "html.too_large", body = Problem),
        (status = 422, description = "link.invalid", body = Problem),
    )
)]
pub async fn post(
    Extension(resolutions): Extension<Arc<Resolutions>>,
    body: Bytes,
) -> Result<(StatusCode, HeaderMap, Json<Resolution>), Problem> {
    let requests = parse(&body, &resolutions)?;
    let started = resolutions.start(requests);
    let mut headers = HeaderMap::new();
    let location = format!("/api/v1/resolutions/{}", started.id);
    if let Ok(value) = HeaderValue::from_str(&location) {
        headers.insert(LOCATION, value);
    }
    Ok((StatusCode::ACCEPTED, headers, Json(started)))
}

/// Reads the current state and items of a resolution (kept for one hour).
#[utoipa::path(
    get,
    path = "/resolutions/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 200, description = "Done", body = Resolution),
        (status = 404, description = "resolution.missing", body = Problem),
    )
)]
pub async fn get(
    Extension(resolutions): Extension<Arc<Resolutions>>,
    Path(id): Path<String>,
) -> Result<Json<Resolution>, Problem> {
    resolutions.get(&id).map(Json).ok_or_else(missing)
}

/// Fetches a resolved image entry over the engine's lane, proxy and header rules and serves it
/// same-origin, up to 5 MB.
#[utoipa::path(
    get,
    path = "/resolutions/{id}/entries/{n}/preview",
    params(("id" = String, Path), ("n" = usize, Path)),
    responses(
        (status = 200, description = "Done", content_type = "application/octet-stream", body = String),
        (status = 404, description = "resolution.missing or resolution.entry_missing", body = Problem),
        (status = 409, description = "resolution.not_image", body = Problem),
        (status = 413, description = "preview.too_large", body = Problem),
        (status = 502, description = "source.unreachable", body = Problem),
    )
)]
pub async fn preview(
    Extension(resolutions): Extension<Arc<Resolutions>>,
    Path((id, raw_index)): Path<(String, String)>,
) -> Result<Response, Problem> {
    let index = raw_index.parse::<usize>().map_err(|_| entry_missing())?;
    let image = resolutions
        .preview(&id, index)
        .await
        .map_err(preview_problem)?;
    let content_type = HeaderValue::from_str(&image.content_type).map_err(|_| not_image())?;
    let mut response = (StatusCode::OK, image.body).into_response();
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, content_type);
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    Ok(response)
}

/// The routes of this part: a member starts a resolution, a viewer reads it and its previews.
pub fn routes(resolutions: Arc<Resolutions>) -> Guarded {
    let router = OpenApiRouter::new()
        .routes(routes!(post))
        .routes(routes!(get))
        .routes(routes!(preview))
        .layer(Extension(resolutions))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(map_response(coded_limit));
    Guarded {
        routes: Routes {
            module: "capture",
            router,
        },
        needs: BTreeMap::from([
            ((Method::POST, "/resolutions"), Role::Member),
            ((Method::GET, "/resolutions/{id}"), Role::Viewer),
            (
                (Method::GET, "/resolutions/{id}/entries/{n}/preview"),
                Role::Viewer,
            ),
        ]),
    }
}
