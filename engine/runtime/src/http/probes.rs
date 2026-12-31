//! `POST /probes`: ask the server about a link before it is added.
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::{Extension, Json};
use bytes::Bytes;
use xd_api_kit::{ApiState, MAX_LIMIT, Problem};
use xd_core::control::{Desired, Query, Snapshot, State as DownloadState, Target};
use xd_core::module::Choice;
use xd_core::source::{Probe, Request, SourceError};

use super::filter::core_limit;
use super::problem::{invalid, unreachable};
use super::support::parse;
use super::wire::{ProbeAnswer, ProbeIn, ProblemBody};
use super::{App, BY, DEFAULT_ROOT, OWNER};

/// What a probe found out, kept for ten minutes so that adding the link does not ask again.
#[derive(Clone, Debug)]
pub struct Draft {
    /// What was asked.
    pub request: Request,
    /// What was answered.
    pub answer: ProbeAnswer,
}

/// A download that is only a question: the lane policies need one to decide.
fn asking(request: &Request) -> Snapshot {
    Snapshot {
        id: String::new(),
        name: String::new(),
        target: Target::default(),
        request: request.clone(),
        desired: Desired::Running,
        state: DownloadState::Running,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: OWNER.to_owned(),
        by: BY.to_owned(),
        group: None,
        plan: xd_core::control::Plan::default(),
        failure: None,
        added_at: 0,
        revision: 0,
    }
}

/// A source that cannot be chosen is no link a user can fix, except when nothing fits.
fn not_chosen(choice: Choice) -> Problem {
    match choice {
        Choice::Nothing => invalid(),
        Choice::Ambiguous(ids) => {
            Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "source.ambiguous")
                .with("sources", ids.join(","))
        }
    }
}

fn not_probed(error: SourceError) -> Problem {
    match error {
        SourceError::AuthRequired => Problem::new(StatusCode::UNAUTHORIZED, "source.sign_in"),
        SourceError::Permanent(failure) => Problem::from_failure(StatusCode::BAD_GATEWAY, failure),
        SourceError::Transient { .. } | SourceError::Changed => unreachable(),
    }
}

impl App {
    /// Asks the source that fits best, over the first lane the policies allow.
    async fn ask(&self, request: &Request) -> Result<Probe, Problem> {
        let (source, lane) = {
            let registry = self.registry.read().await;
            let source = registry
                .source(request)
                .map(Arc::clone)
                .map_err(not_chosen)?;
            let lanes = registry.lanes(&asking(request)).await;
            let lane = lanes.first().map(|lane| Arc::clone(lane));
            (source, lane.ok_or_else(unreachable)?)
        };
        source
            .probe(request, lane.as_ref())
            .await
            .map_err(not_probed)
    }

    async fn duplicate_of(&self, api: &ApiState, link: &str) -> Option<String> {
        if let Some(supervisor) = &self.supervisor {
            return supervisor.duplicate_of(link).await;
        }
        let page = api
            .downloads
            .list(Query {
                limit: core_limit(MAX_LIMIT),
                ..Query::default()
            })
            .await;
        xd_core::dedupe::duplicate_of(link, &page.items)
    }

    async fn answer(
        &self,
        probe: &Probe,
        duplicate_of: Option<String>,
    ) -> Result<ProbeAnswer, Problem> {
        let item = probe.items.first().ok_or_else(unreachable)?;
        let page = item
            .content_type
            .as_deref()
            .is_some_and(|kind| kind.starts_with("text/html"));
        Ok(ProbeAnswer {
            draft: format!("dr_{}", &crate::new_key()[..26]),
            kind: if page { "page" } else { "file" },
            name: item.name.clone(),
            size: item.size,
            resumable: probe.resumable,
            content_type: item.content_type.clone(),
            duplicate_of,
            exists: false,
            free_bytes: self.files.free(DEFAULT_ROOT).await.unwrap_or(0),
        })
    }
}

/// Asks the server for name and size. `draft` keeps the first data for 10 minutes.
#[utoipa::path(
    post,
    path = "/probes",
    request_body = ProbeIn,
    responses(
        (status = 200, description = "Done", body = ProbeAnswer),
        (status = 401, description = "source.sign_in", body = ProblemBody),
        (status = 422, description = "link.invalid", body = ProblemBody),
        (status = 502, description = "source.unreachable", body = ProblemBody),
    ),
)]
pub(super) async fn probe(
    State(api): State<ApiState>,
    Extension(app): Extension<Arc<App>>,
    body: Bytes,
) -> Result<Json<ProbeAnswer>, Problem> {
    let request = parse::<ProbeIn>(&body)?.link().request()?;
    let probed = app.ask(&request).await?;
    let duplicate_of = app.duplicate_of(&api, &request.link).await;
    let answer = app.answer(&probed, duplicate_of).await?;
    app.drafts.put(
        answer.draft.clone(),
        Draft {
            request,
            answer: answer.clone(),
        },
    );
    Ok(Json(answer))
}
