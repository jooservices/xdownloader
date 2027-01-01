//! The module of the web links, so that the engine can load `http` and `https` addresses.
use std::sync::Arc;

use async_trait::async_trait;
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError};
use xd_source_http::HttpSource;

/// Gives the engine the source `http`.
pub(crate) struct HttpModule;

#[async_trait]
impl Module for HttpModule {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "http",
            requires: &[],
            capabilities: &[],
            settings_schema: "{}",
        }
    }

    async fn start(&self, cx: Context) -> Result<Contributions, ModuleError> {
        let mut adds = Contributions::default();
        adds.sources
            .push(Arc::new(HttpSource::new().with_secrets(cx.secrets.clone())));
        Ok(adds)
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::broadcast;
    use xd_core::control::Events;
    use xd_core::module::Registry;
    use xd_core::source::Request;

    #[tokio::test]
    async fn the_engine_starts_with_the_http_source() {
        let (cx, _settings) = crate::test_context(&Events(broadcast::channel(4).0));
        let registry = Registry::start(crate::modules(), cx).await;
        let request = Request {
            link: "https://example.invalid/a.bin".into(),
            ..Request::default()
        };
        assert_eq!(registry.source(&request).unwrap().id(), "http");
        assert!(registry.failed.iter().all(|(id, _)| *id != "http"));
    }
}
