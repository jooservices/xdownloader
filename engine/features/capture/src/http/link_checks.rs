//! `POST /link-checks`: which links are alive, without loading the files.
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::http::{Method, StatusCode};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa::openapi::schema::{ObjectBuilder, OneOfBuilder, Schema, Type};
use utoipa_axum::{router::OpenApiRouter, routes};
use xd_api_kit::{Guarded, Problem, Role, Routes};
use xd_core::source::Request;

use crate::app::alive::{Alive, Checker};

/// The most links in one request.
const MOST: usize = 200;

/// The links to check.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// At most 200.
    links: Vec<String>,
}

/// The answer for one link.
#[derive(Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct LinkCheck {
    /// The link as it was sent.
    pub link: String,
    /// `None`: not known.
    #[schema(schema_with = flag)]
    pub alive: Option<bool>,
    /// Size of the file, when the server tells it.
    #[schema(schema_with = number)]
    pub size: Option<u64>,
    /// Why it is not alive, for example `source.missing`.
    #[schema(schema_with = text)]
    pub code: Option<String>,
}

/// The file of the API says `oneOf` a type and null, so the code says it the same way.
fn or_null(kind: Type) -> Schema {
    OneOfBuilder::new()
        .item(ObjectBuilder::new().schema_type(kind))
        .item(ObjectBuilder::new().schema_type(Type::Null))
        .build()
        .into()
}

fn flag() -> Schema {
    or_null(Type::Boolean)
}

fn number() -> Schema {
    or_null(Type::Integer)
}

fn text() -> Schema {
    or_null(Type::String)
}

impl LinkCheck {
    fn of(link: String, alive: Alive) -> Self {
        let (alive, size, code) = match alive {
            Alive::Yes { size } => (Some(true), size, None),
            Alive::No { code } => (Some(false), None, Some(code)),
            Alive::Unknown => (None, None, None),
        };
        Self {
            link,
            alive,
            size,
            code,
        }
    }
}

fn invalid() -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "link.invalid")
}

/// `scheme://host...` without spaces or control characters.
fn well_formed(link: &str) -> bool {
    let Some((scheme, rest)) = link.split_once("://") else {
        return false;
    };
    let scheme_ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    let host_ok = !rest.starts_with(['/', '?', '#']) && !rest.is_empty();
    scheme_ok && host_ok && !link.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn parse(body: &[u8]) -> Result<Vec<String>, Problem> {
    let input: Input = serde_json::from_slice(body).map_err(|_| invalid())?;
    if input.links.len() > MOST {
        return Err(invalid().with("most", MOST));
    }
    // The link may hold a token, so the answer names its place and not its text.
    match input.links.iter().position(|link| !well_formed(link)) {
        Some(index) => Err(invalid().with("index", index)),
        None => Ok(input.links),
    }
}

/// Asks every link and answers in the order of the request.
#[utoipa::path(
    post,
    path = "/link-checks",
    request_body = Input,
    responses(
        (status = 200, body = Vec<LinkCheck>),
        (status = 422, body = Problem),
    )
)]
pub async fn post(
    Extension(checker): Extension<Arc<Checker>>,
    body: Bytes,
) -> Result<Json<Vec<LinkCheck>>, Problem> {
    let links = parse(&body)?;
    let requests: Vec<Request> = links
        .iter()
        .map(|link| Request {
            link: link.clone(),
            ..Request::default()
        })
        .collect();
    let answers = checker.check_all(&requests).await;
    Ok(Json(
        links
            .into_iter()
            .zip(answers)
            .map(|(link, alive)| LinkCheck::of(link, alive))
            .collect(),
    ))
}

/// The routes of this part. Asking links reaches other servers, so a member may do it.
pub fn routes(checker: Arc<Checker>) -> Guarded {
    let router = OpenApiRouter::new()
        .routes(routes!(post))
        .layer(Extension(checker));
    Guarded {
        routes: Routes {
            module: "capture",
            router,
        },
        needs: BTreeMap::from([((Method::POST, "/link-checks"), Role::Member)]),
    }
}
