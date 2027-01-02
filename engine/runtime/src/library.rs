//! The library module: its settings include the folders remembered for Save to.

use std::sync::Arc;

use async_trait::async_trait;
use jiff_library::tz::TimeZone;
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError};
use xd_feature_library::{Categories, Clock};

use crate::commands::now_ms;

/// The system clock in UTC, until the schedule module has a time zone.
pub(crate) struct SystemClock;

#[async_trait]
impl Clock for SystemClock {
    async fn zone(&self) -> TimeZone {
        TimeZone::UTC
    }

    fn now(&self) -> i64 {
        now_ms()
    }
}

/// Gives the engine the settings of the library, including `recent_folders`, and the categories
/// that place a download in the folder of its type and site.
pub(crate) struct LibraryModule {
    categories: Arc<Categories>,
}

impl LibraryModule {
    pub(crate) fn new(categories: Arc<Categories>) -> Self {
        Self { categories }
    }
}

#[async_trait]
impl Module for LibraryModule {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: xd_feature_library::MODULE,
            requires: &[],
            capabilities: &[],
            settings_schema: xd_feature_library::SETTINGS_SCHEMA,
        }
    }

    async fn start(&self, _cx: Context) -> Result<Contributions, ModuleError> {
        let mut adds = Contributions::default();
        adds.placers.push(self.categories.clone());
        Ok(adds)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio::sync::watch;
    use xd_core::control::{Events, Stop};
    use xd_core::module::Registry;
    use xd_platform_os::fake::FakeOs;

    use super::*;
    use crate::{Computer, EngineFile, Options, serve};

    #[tokio::test]
    async fn the_library_module_starts_with_its_settings() {
        let (cx, _settings) = crate::test_context(&Events(broadcast_events()));
        let module = Arc::new(LibraryModule::new(categories().await));
        let registry = Registry::start(vec![module.clone()], cx).await;
        assert!(registry.failed.is_empty());
        assert_eq!(module.manifest().id, "library");
        assert!(registry.manifests().any(|man| man.id == "library"));
    }

    async fn categories() -> Arc<Categories> {
        let dir = tempfile::tempdir().unwrap();
        let pool = xd_store_kit::open(&dir.path().join("engine.db"))
            .await
            .unwrap();
        let files = crate::disk(&dir.path().join("downloads")).unwrap();
        let events = Events(broadcast_events());
        Arc::new(Categories::new(pool, files, events, Arc::new(SystemClock)))
    }

    #[tokio::test]
    async fn the_system_clock_is_utc_and_runs() {
        assert_eq!(SystemClock.zone().await, TimeZone::UTC);
        assert!(SystemClock.now() > 1_700_000_000_000);
    }

    #[tokio::test]
    async fn the_library_module_gives_the_categories_as_a_placer() {
        let (cx, _settings) = crate::test_context(&Events(broadcast_events()));
        let adds = LibraryModule::new(categories().await)
            .start(cx)
            .await
            .unwrap();
        assert_eq!(adds.placers.len(), 1);
    }

    fn broadcast_events() -> tokio::sync::broadcast::Sender<xd_core::control::Event> {
        tokio::sync::broadcast::channel(4).0
    }

    struct Engine {
        dir: tempfile::TempDir,
        port: u16,
        key: String,
        stop: watch::Sender<bool>,
        task: tokio::task::JoinHandle<Result<(), crate::StartError>>,
    }

    impl Engine {
        async fn start() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let (stop, rx) = watch::channel(false);
            let options = Options {
                rule_keys: Vec::new(),
                home: dir.path().to_path_buf(),
                port: 0,
                open_browser: false,
                web_dir: None,
                listen: Some(crate::http::Listen {
                    address: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                    allow_remote: false,
                }),
            };
            let computer = Computer {
                os: Arc::new(FakeOs::default()),
                folder: dir.path().join("downloads"),
            };
            let mut task = tokio::spawn(serve(options, Stop(rx), crate::modules(), computer));
            let port = loop {
                if let Some(file) = EngineFile::read(dir.path())
                    && file.port > 0
                {
                    break file.port;
                }
                tokio::select! {
                    result = &mut task => panic!("the engine ended before readiness: {result:?}"),
                    () = tokio::time::sleep(Duration::from_millis(20)) => {}
                }
            };
            let key = std::fs::read_to_string(dir.path().join("engine.key")).unwrap();
            Self {
                dir,
                port,
                key,
                stop,
                task,
            }
        }

        async fn stop(self) {
            self.stop.send(true).unwrap();
            self.task.await.unwrap().unwrap();
            assert!(EngineFile::read(self.dir.path()).is_none());
        }

        async fn call(&self, method: &str, path: &str, body: Option<&str>) -> (u16, Value) {
            let payload = body.unwrap_or("");
            let lines = [
                format!("{method} {path} HTTP/1.1"),
                "Host: 127.0.0.1".to_owned(),
                "Connection: close".to_owned(),
                format!("Authorization: Bearer {}", self.key),
                "Content-Type: application/json".to_owned(),
                format!("Content-Length: {}", payload.len()),
            ];
            let bytes = format!("{}\r\n\r\n{payload}", lines.join("\r\n"));
            let mut stream = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
            stream.write_all(bytes.as_bytes()).await.unwrap();
            let mut received = Vec::new();
            stream.read_to_end(&mut received).await.unwrap();
            let text = String::from_utf8(received).unwrap();
            let (status_line, rest) = text.split_once("\r\n").unwrap();
            let code = status_line.split(' ').nth(1).unwrap().parse().unwrap();
            let json = rest.split_once("\r\n\r\n").map_or("", |(_, raw)| raw);
            (
                code,
                serde_json::from_str(json.trim()).unwrap_or(Value::Null),
            )
        }

        async fn add(&self, folder: Option<&str>) -> Value {
            let body = match folder {
                Some(folder) => json!({
                    "url": format!("https://example.invalid/{folder}.bin"),
                    "desired_state": "paused",
                    "target": { "folder": folder }
                }),
                None => json!({
                    "url": "https://example.invalid/plain.bin",
                    "desired_state": "paused"
                }),
            };
            let (status, item) = self
                .call("POST", "/api/v1/downloads", Some(&body.to_string()))
                .await;
            assert_eq!(status, 201, "{item}");
            item
        }

        async fn recent(&self) -> Vec<String> {
            let (status, body) = self
                .call("GET", "/api/v1/modules/library/settings", None)
                .await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(
                body["schema"]["properties"]["recent_folders"]["maxItems"],
                10
            );
            body["value"]["recent_folders"]
                .as_array()
                .expect("a list")
                .iter()
                .map(|item| item.as_str().expect("text").to_owned())
                .collect()
        }
    }

    fn named(number: u8) -> String {
        format!("f{number:02}")
    }

    #[tokio::test]
    async fn ac1_eleven_downloads_keep_the_ten_newest_folders() {
        let engine = Engine::start().await;
        assert!(engine.recent().await.is_empty());
        for number in 1..=11 {
            engine.add(Some(&named(number))).await;
        }
        let ten: Vec<_> = (2..=11).rev().map(named).collect();
        assert_eq!(engine.recent().await, ten);
        engine.add(Some("f05")).await;
        assert_eq!(
            engine.recent().await,
            [
                "f05", "f11", "f10", "f09", "f08", "f07", "f06", "f04", "f03", "f02"
            ]
        );
        engine.add(None).await;
        assert_eq!(
            engine.recent().await,
            [
                "f05", "f11", "f10", "f09", "f08", "f07", "f06", "f04", "f03", "f02"
            ]
        );
        engine.stop().await;
    }
}
