//! The capture feature mounted in the engine: browser clicks, page resolutions and link checks.
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::RwLock;
use xd_api_kit::Routes;
use xd_core::lane::Lane;
use xd_core::module::Registry;
use xd_core::source::{Resolver, Source};
use xd_feature_capture::app::alive::Checker;
use xd_feature_capture::app::challenge::{Challenges, Looker};
use xd_feature_capture::app::policy::MissedStore;
use xd_feature_capture::app::resolve::{PageResolver, Resolutions};
use xd_lane_direct::DirectLane;
use xd_store_kit::{Pool, StoreError};

fn now_ms() -> i64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}

struct Parts {
    sources: Vec<Arc<dyn Source>>,
    resolvers: Vec<Arc<dyn Resolver>>,
    lane: Arc<dyn Lane>,
}

async fn parts(registry: &RwLock<Registry>) -> Parts {
    let reg = registry.read().await;
    let sources = reg
        .adds()
        .flat_map(|adds| adds.sources.iter().cloned())
        .collect();
    let mut resolvers: Vec<Arc<dyn Resolver>> = reg
        .adds()
        .flat_map(|adds| adds.resolvers.iter().cloned())
        .collect();
    if !resolvers.iter().any(|resolver| resolver.id() == "page") {
        resolvers.push(Arc::new(PageResolver));
    }
    let lane = reg
        .adds()
        .flat_map(|adds| adds.lanes.iter().cloned())
        .next()
        .unwrap_or_else(|| Arc::new(DirectLane));
    Parts {
        sources,
        resolvers,
        lane,
    }
}

/// What sees a human check, asking over the first lane of the registry.
pub async fn looker(registry: &RwLock<Registry>) -> Arc<dyn Challenges> {
    Arc::new(Looker::new(parts(registry).await.lane))
}

/// The page resolutions of this engine. One is shared by the `/resolutions` routes and by the
/// adding of downloads, so a file chosen from a page gets the page and the headers it was found with.
pub async fn resolutions(registry: &RwLock<Registry>) -> Arc<Resolutions> {
    let Parts {
        resolvers, lane, ..
    } = parts(registry).await;
    Arc::new(Resolutions::new(resolvers, lane))
}

/// What the engine shares between its parts: the looker of human checks and the page resolutions.
pub async fn shared(registry: &RwLock<Registry>) -> (Arc<dyn Challenges>, Arc<Resolutions>) {
    (looker(registry).await, resolutions(registry).await)
}

/// Prepares the capture tables and returns the guarded `/captures`, `/resolutions` and
/// `/link-checks` routes.
///
/// # Errors
/// The error of the store.
pub async fn mount(pool: &Pool, registry: &RwLock<Registry>) -> Result<Vec<Routes>, StoreError> {
    mount_with(pool, registry, resolutions(registry).await).await
}

/// [`mount`] with the page resolutions that the downloads also use.
///
/// # Errors
/// The error of the store.
pub async fn mount_with(
    pool: &Pool,
    registry: &RwLock<Registry>,
    resolutions: Arc<Resolutions>,
) -> Result<Vec<Routes>, StoreError> {
    xd_feature_capture::prepare(pool).await?;
    let Parts { sources, lane, .. } = parts(registry).await;
    let looker = Arc::new(Looker::new(Arc::clone(&lane)));
    let checker = Arc::new(Checker::new(sources, lane));
    let clock: xd_feature_capture::http::captures::Clock = Arc::new(now_ms);
    let missed = Arc::new(MissedStore::new());
    Ok(xd_api_kit::guard(vec![
        xd_feature_capture::http::captures::routes_full(
            Arc::clone(&clock),
            looker,
            Arc::clone(&missed),
        ),
        xd_feature_capture::http::policy::routes_with(clock, missed),
        xd_feature_capture::http::resolutions::routes(resolutions),
        xd_feature_capture::http::link_checks::routes(checker),
    ]))
}
