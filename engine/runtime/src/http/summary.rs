//! `GET /summary`: how many downloads are in each state and how fast they load together.
use std::sync::Arc;

use axum::http::StatusCode;
use axum::{Extension, Json};
use serde::Serialize;
use utoipa::ToSchema;
use xd_api_kit::{Problem, ProgressHub};
use xd_core::control::{Query, Snapshot, State};
use xd_test_kit::store_suite::{DownloadStore, StoreError};

use super::wire::ProblemBody;
use super::{App, OWNER};

/// The longest page the stores give.
const PAGE: u16 = 500;

/// What the frame of the Web UI shows.
#[derive(Debug, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct Summary {
    /// What all running downloads load together.
    pub bytes_per_sec: u64,
    /// The downloads by state.
    pub counts: Counts,
}

/// The number of downloads in each group of states.
#[derive(Debug, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct Counts {
    /// The sum of all states.
    pub all: u64,
    /// Running.
    pub running: u64,
    /// Waiting for their turn.
    pub queued: u64,
    /// Paused.
    pub paused: u64,
    /// Finished.
    pub completed: u64,
    /// Failed and held: they wait for the user.
    pub attention: u64,
}

/// Reads every download of these states, one page after the other, and lets `each` see it.
async fn walk(
    store: &dyn DownloadStore,
    owner: Option<&str>,
    states: &[State],
    mut each: impl FnMut(&Snapshot),
) -> Result<u64, StoreError> {
    let mut query = Query {
        owner: owner.map(str::to_owned),
        states: states.to_vec(),
        limit: PAGE,
        ..Query::default()
    };
    let mut count = 0;
    loop {
        let page = store.list(&query).await?;
        count += page.items.len() as u64;
        page.items.iter().for_each(&mut each);
        match page.next {
            Some(next) => query.after = Some(next),
            None => return Ok(count),
        }
    }
}

/// [`summary`] that says when the store fails.
///
/// # Errors
/// The error of the store.
pub async fn try_summary(
    store: &dyn DownloadStore,
    hub: &ProgressHub,
    owner: Option<&str>,
) -> Result<Summary, StoreError> {
    let mut bytes_per_sec = 0;
    let running = walk(store, owner, &[State::Running], |download| {
        bytes_per_sec += hub.speed_of(&download.id);
    })
    .await?;
    let count = async |states: &[State]| walk(store, owner, states, |_| ()).await;
    let counts = Counts {
        all: 0,
        running,
        queued: count(&[State::Queued]).await?,
        paused: count(&[State::Paused]).await?,
        completed: count(&[State::Completed]).await?,
        attention: count(&[State::Failed, State::Held]).await?,
    };
    let all = counts.running + counts.queued + counts.paused + counts.completed + counts.attention;
    Ok(Summary {
        bytes_per_sec,
        counts: Counts { all, ..counts },
    })
}

/// The counts by state and the speed of the downloads that run. A store that fails counts as
/// empty here; the route asks [`try_summary`] and tells the client.
pub async fn summary(store: &dyn DownloadStore, hub: &ProgressHub, owner: Option<&str>) -> Summary {
    try_summary(store, hub, owner).await.unwrap_or_default()
}

/// What a failing store tells the client.
fn refused(error: StoreError) -> Problem {
    let (status, code) = match error {
        StoreError::Full => (StatusCode::INSUFFICIENT_STORAGE, "disk.full"),
        StoreError::Busy => (StatusCode::SERVICE_UNAVAILABLE, "store.busy"),
        StoreError::Damaged(_) => (StatusCode::INTERNAL_SERVER_ERROR, "store.damaged"),
        StoreError::Newer { .. } => (StatusCode::INTERNAL_SERVER_ERROR, "store.newer"),
        StoreError::Sql(_) => (StatusCode::INTERNAL_SERVER_ERROR, "store.failed"),
    };
    Problem::new(status, code)
}

/// The counts and the total speed.
#[utoipa::path(
    get,
    path = "/summary",
    responses(
        (status = 200, description = "Done", body = Summary),
        (status = 401, description = "access.no_key", body = ProblemBody),
        (status = 403, description = "access.denied", body = ProblemBody),
    ),
)]
pub(super) async fn read(Extension(app): Extension<Arc<App>>) -> Result<Json<Summary>, Problem> {
    let found = try_summary(&*app.desk.store, &app.desk.hub, Some(OWNER)).await;
    found.map(Json).map_err(refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_of_the_store_has_its_status_and_code() {
        let all = [
            (StoreError::Full, 507, "disk.full"),
            (StoreError::Busy, 503, "store.busy"),
            (StoreError::Damaged("x".into()), 500, "store.damaged"),
            (
                StoreError::Newer {
                    found: 3,
                    supported: 2,
                },
                500,
                "store.newer",
            ),
            (StoreError::Sql("x".into()), 500, "store.failed"),
        ];
        for (error, status, code) in all {
            let problem = refused(error);
            assert_eq!(
                (problem.status.as_u16(), problem.code.as_ref()),
                (status, code)
            );
        }
    }
}
