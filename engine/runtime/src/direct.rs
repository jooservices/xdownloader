//! The module of the normal lane, so that the engine has a way through the network.
use std::sync::Arc;

use async_trait::async_trait;
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError};
use xd_lane_direct::DirectLane;

/// Gives the engine the lane `direct`.
pub(crate) struct DirectModule;

#[async_trait]
impl Module for DirectModule {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "direct",
            requires: &[],
            capabilities: &[],
            settings_schema: "{}",
        }
    }

    async fn start(&self, _cx: Context) -> Result<Contributions, ModuleError> {
        let mut adds = Contributions::default();
        adds.lanes.push(Arc::new(DirectLane));
        Ok(adds)
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::broadcast;
    use xd_core::control::Events;
    use xd_core::module::Registry;

    #[tokio::test]
    async fn the_engine_starts_with_the_direct_lane() {
        let (cx, _settings) = crate::test_context(&Events(broadcast::channel(4).0));
        let registry = Registry::start(crate::modules(), cx).await;
        let lanes: Vec<_> = registry.adds().flat_map(|a| &a.lanes).collect();
        assert_eq!(lanes.len(), 1);
        assert_eq!(lanes[0].id(), "direct");
        // The module of the browser may fail on a computer that has none: it is no matter here.
        assert!(registry.failed.iter().all(|(id, _)| *id != "direct"));
    }
}
