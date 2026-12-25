//! `POST /error-reports`: the text of a report. Nothing is sent.
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::http::{Method, StatusCode};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use xd_api_kit::{ApiState, Guarded, Problem, Role, Routes};

use crate::app::report::{Build, LEAST_HOURS, MOST_HOURS, build};

/// How many hours the report covers.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// 1 to 24.
    hours: i64,
}

/// The report.
#[derive(Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct Text {
    /// The text the user may send to us.
    pub text: String,
}

fn hours(body: &[u8]) -> Result<i64, Problem> {
    let refused = || {
        Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "report.hours")
            .with("least", LEAST_HOURS)
            .with("most", MOST_HOURS)
    };
    let input: Input = serde_json::from_slice(body).map_err(|_| refused())?;
    Some(input.hours)
        .filter(|n| (LEAST_HOURS..=MOST_HOURS).contains(n))
        .ok_or_else(refused)
}

/// Builds the report of the last hours.
#[utoipa::path(
    post,
    path = "/error-reports",
    request_body = Input,
    responses((status = 201, description = "Created", body = Text), (status = 422, body = Problem))
)]
pub async fn post(
    axum::extract::State(api): axum::extract::State<ApiState>,
    Extension(facts): Extension<Arc<dyn Build>>,
    body: Bytes,
) -> Result<(StatusCode, Json<Text>), Problem> {
    let report = build(&api.pool, &*facts, hours(&body)?).await?;
    Ok((
        StatusCode::CREATED,
        Json(Text {
            text: report.text(),
        }),
    ))
}

/// The routes of the feature with the role that each needs.
pub fn routes(facts: Arc<dyn Build>) -> Guarded {
    let router = OpenApiRouter::new()
        .routes(routes!(post))
        .layer(Extension(facts));
    Guarded {
        routes: Routes {
            module: "insight",
            router,
        },
        needs: BTreeMap::from([((Method::POST, "/error-reports"), Role::Member)]),
    }
}
