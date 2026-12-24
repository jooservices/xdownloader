//! `POST /ai-previews`: the text that would be sent. Nothing is sent.
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::http::{Method, StatusCode};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use xd_api_kit::{Guarded, Problem, Role, Routes};

use crate::app::{Assist, preview};
use crate::providers::AiError;

/// What the client sends.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Input {
    /// What the answer is for.
    purpose: String,
    /// The download, or another id, when the text belongs to one.
    subject: Option<String>,
}

/// What would be sent.
#[derive(Serialize, ToSchema)]
struct Output {
    /// The provider named in the settings.
    provider: String,
    /// The hidden text. It is exactly the text a later ask sends.
    text: String,
}

/// The catalogue has no code for a damaged body. The field the body must have is `purpose`.
fn damaged() -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "setting.invalid").with("field", "purpose")
}

fn parse(body: &[u8]) -> Result<Input, Problem> {
    serde_json::from_slice(body).map_err(|_| damaged())
}

fn refused(error: AiError) -> Problem {
    Problem::new(StatusCode::CONFLICT, error.code())
}

/// Shows the hidden text. The assistant is not called.
#[utoipa::path(
    post,
    path = "/ai-previews",
    operation_id = "postAiPreviews",
    tag = "ai-previews",
    request_body = Input,
    responses(
        (status = 200, description = "Done", body = Output),
        (status = 409, description = "assist.off", body = Problem),
    )
)]
async fn post(
    Extension(assist): Extension<Arc<Assist>>,
    body: Bytes,
) -> Result<Json<Output>, Problem> {
    let input = parse(&body)?;
    let shown = preview(&assist, &input.purpose, input.subject.as_deref())
        .await
        .map_err(refused)?;
    Ok(Json(Output {
        provider: shown.provider,
        text: shown.text,
    }))
}

/// The route. A member may look; a viewer may not. While the assistant is off the answer is
/// `assist.off` and nothing is sent.
#[must_use]
pub fn routes(assist: Arc<Assist>) -> Guarded {
    let router = OpenApiRouter::new()
        .routes(routes!(post))
        .layer(Extension(assist));
    Guarded {
        routes: Routes {
            module: "assist",
            router,
        },
        needs: BTreeMap::from([((Method::POST, "/ai-previews"), Role::Member)]),
    }
}
