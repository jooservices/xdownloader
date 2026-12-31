//! The capture feature mounted in the engine: browser clicks, page resolutions and link checks.
use std::sync::Arc;

use tokio::sync::RwLock;
use xd_api_kit::Routes;
use xd_core::lane::Lane;
use xd_core::module::Registry;
use xd_core::source::{Resolver, Source};
use xd_feature_capture::app::alive::Checker;
use xd_feature_capture::app::resolve::{PageResolver, Resolutions};
use xd_lane_direct::DirectLane;
use xd_store_kit::{Pool, StoreError};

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

/// Prepares the capture tables and returns the guarded `/captures`, `/resolutions` and
/// `/link-checks` routes.
///
/// # Errors
/// The error of the store.
pub async fn mount(pool: &Pool, registry: &RwLock<Registry>) -> Result<Vec<Routes>, StoreError> {
    xd_feature_capture::prepare(pool).await?;
    let Parts {
        sources,
        resolvers,
        lane,
    } = parts(registry).await;
    let resolutions = Arc::new(Resolutions::new(resolvers, Arc::clone(&lane)));
    let checker = Arc::new(Checker::new(sources, lane));
    Ok(xd_api_kit::guard(vec![
        xd_feature_capture::http::captures::routes(),
        xd_feature_capture::http::resolutions::routes(resolutions),
        xd_feature_capture::http::link_checks::routes(checker),
    ]))
}
