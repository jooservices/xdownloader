//! The insight feature mounted in the engine: download logs, lane gain and error reports.
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::Request;
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use xd_api_kit::{Actor, Role, Routes, may};
use xd_core::control::Downloads;
use xd_insight::app::report::Build;
use xd_insight::http::gain::{Measured, Measures};
use xd_store_kit::{Pool, StoreError};

use crate::commands::now_ms;

/// Build and system facts that the runtime already knows for `POST /error-reports`.
struct RuntimeBuild {
    modules: Vec<String>,
}

impl Build for RuntimeBuild {
    fn engine(&self) -> String {
        env!("CARGO_PKG_VERSION").to_owned()
    }

    fn web(&self) -> String {
        "unknown".to_owned()
    }

    fn system(&self) -> String {
        std::env::consts::OS.to_owned()
    }

    fn arch(&self) -> String {
        std::env::consts::ARCH.to_owned()
    }

    fn modules(&self) -> Vec<(String, String)> {
        self.modules
            .iter()
            .map(|id| (id.clone(), env!("CARGO_PKG_VERSION").to_owned()))
            .collect()
    }

    fn now(&self) -> i64 {
        now_ms()
    }
}

/// Lane measurements until multi-lane transfers record per-lane shares: known downloads report no
/// second-lane shares (`gain.one_lane`), unknown downloads report `download.missing`.
struct SingleLaneMeasures {
    downloads: Arc<dyn Downloads>,
}

#[async_trait]
impl Measures for SingleLaneMeasures {
    async fn measured(&self, id: &str) -> Option<Measured> {
        let download = self.downloads.get(id).await?;
        Some(Measured {
            owner: download.owner,
            shares: Vec::new(),
            main: String::new(),
            total: Duration::ZERO,
        })
    }
}

/// Enforces the `Member` role on `POST /error-reports`.
async fn require_member(actor: Actor, request: Request, next: Next) -> Response {
    match may(&actor, Role::Member, None) {
        Ok(()) => next.run(request).await,
        Err(problem) => problem.into_response(),
    }
}

/// Prepares the insight tables and returns the mounted `/downloads/{id}/log`,
/// `/downloads/{id}/gain` and `/error-reports` routes.
///
/// # Errors
/// The error of the store.
pub async fn mount(
    pool: &Pool,
    downloads: Arc<dyn Downloads>,
    modules: Vec<String>,
) -> Result<Routes, StoreError> {
    xd_insight::prepare(pool).await?;
    let measures: Arc<dyn Measures> = Arc::new(SingleLaneMeasures { downloads });
    let facts: Arc<dyn Build> = Arc::new(RuntimeBuild { modules });
    let report = xd_insight::http::report::routes(facts)
        .routes
        .router
        .layer(from_fn(require_member));
    let router = xd_insight::http::log::routes()
        .routes
        .router
        .merge(xd_insight::http::gain::routes(measures).routes.router)
        .merge(report);
    Ok(Routes {
        module: xd_insight::MODULE,
        router,
    })
}
