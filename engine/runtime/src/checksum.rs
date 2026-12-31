//! Checksum step registration and the post-download step runner (`library::app::after`).
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::{RwLock, watch};
use xd_core::control::{Downloads, Events, Secrets};
use xd_core::lane::{Lane, Lanes};
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError, Registry};
use xd_core::step::Step;
use xd_feature_library::{Completed, CompletedLookup, Runner};
use xd_step_checksum::Checksum;
use xd_store_kit::Pool;

use crate::transfer::final_place;

/// Gives the engine the post-download step `checksum`.
pub(crate) struct ChecksumModule;

#[async_trait]
impl Module for ChecksumModule {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "checksum",
            requires: &[],
            capabilities: &[],
            settings_schema: "{}",
        }
    }

    async fn start(&self, _cx: Context) -> Result<Contributions, ModuleError> {
        let mut adds = Contributions::default();
        adds.steps.push(Arc::new(Checksum));
        Ok(adds)
    }
}

/// Ensures [`ChecksumModule`] is in `all` when no module with id `"checksum"` was supplied.
pub(crate) fn register(all: &mut Vec<Arc<dyn Module>>) {
    if !all.iter().any(|module| module.manifest().id == "checksum") {
        all.push(Arc::new(ChecksumModule));
    }
}

struct AllowedLanes(Vec<Arc<dyn Lane>>);

#[async_trait]
impl Lanes for AllowedLanes {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        self.0.clone()
    }

    async fn changed(&self) {
        std::future::pending::<()>().await;
    }
}

struct RuntimeLookup {
    downloads: Arc<dyn Downloads>,
    registry: Arc<RwLock<Registry>>,
    folder: PathBuf,
}

#[async_trait]
impl CompletedLookup for RuntimeLookup {
    async fn lookup(&self, id: &str) -> Option<Completed> {
        let download = self.downloads.get(id).await?;
        let lanes = self
            .registry
            .read()
            .await
            .lanes(&download)
            .await
            .into_iter()
            .cloned()
            .collect();
        let path = self.folder.join(final_place(&download).path);
        Some(Completed {
            download,
            files: vec![path],
            lanes: Arc::new(AllowedLanes(lanes)),
        })
    }
}

/// Builds the post-download step runner wired to every step currently registered in `registry`.
pub(crate) async fn after_runner(
    pool: Pool,
    registry: Arc<RwLock<Registry>>,
    downloads: Arc<dyn Downloads>,
    secrets: Arc<dyn Secrets>,
    events: Events,
    settings: watch::Receiver<Value>,
    folder: PathBuf,
) -> Arc<Runner> {
    let steps: Vec<Arc<dyn Step>> = registry
        .read()
        .await
        .adds()
        .flat_map(|adds| adds.steps.iter().cloned())
        .collect();
    let lookup: Arc<dyn CompletedLookup> = Arc::new(RuntimeLookup {
        downloads,
        registry,
        folder,
    });
    Arc::new(Runner::new(pool, steps, secrets, events, settings, lookup))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tokio::sync::broadcast;
    use xd_core::control::{Desired, New};
    use xd_core::source::Request;
    use xd_platform_files::DiskFiles;

    #[tokio::test]
    async fn checksum_module_registers_step_once() {
        let mut all: Vec<Arc<dyn Module>> = Vec::new();
        register(&mut all);
        register(&mut all);
        assert_eq!(all.len(), 1);
        let (cx, _settings) = crate::test_context(&Events(broadcast::channel(4).0));
        let registry = Registry::start(all, cx).await;
        let steps: Vec<_> = registry.adds().flat_map(|a| &a.steps).collect();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].id(), "checksum");
    }

    #[tokio::test]
    async fn lookup_resolves_completed_download_and_returns_none_for_missing() {
        let dir = tempfile::tempdir().unwrap();
        let pool = xd_store_kit::open(&dir.path().join("engine.db"))
            .await
            .unwrap();
        let store = Arc::new(
            crate::store::SqliteDownloads::open(pool.clone())
                .await
                .unwrap(),
        );
        xd_insight::prepare(&pool).await.unwrap();
        let files = Arc::new(DiskFiles::new(BTreeMap::new()));
        let registry = Arc::new(RwLock::new(Registry::default()));
        let events = Events(broadcast::channel(8).0);
        let work = Arc::new(crate::transfer::Transfer::new(
            registry.clone(),
            files,
            Arc::new(xd_api_kit::ProgressHub::new()),
        ));
        let commands = Arc::new(crate::commands::Commands::new(store, work, events));
        let id = commands
            .add(New {
                request: Request {
                    link: "https://example.invalid/a.bin".into(),
                    ..Request::default()
                },
                desired: Desired::Paused,
                owner: "local".into(),
                by: "user".into(),
                ..New::default()
            })
            .await
            .unwrap();

        let lookup = RuntimeLookup {
            downloads: commands,
            registry,
            folder: dir.path().join("downloads"),
        };
        assert!(lookup.lookup("dl_missing").await.is_none());
        let found = lookup.lookup(&id).await.expect("found");
        assert_eq!(found.download.id, id);
        assert_eq!(
            found.files,
            vec![dir.path().join("downloads").join("a.bin")]
        );
        assert!(found.lanes.allowed().is_empty());
    }
}
