//! The library module: its settings include the folders remembered for Save to.

use async_trait::async_trait;
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError};

/// Gives the engine the settings of the library, including `recent_folders`.
pub(crate) struct LibraryModule;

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
        Ok(Contributions::default())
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
    async fn the_library_module_starts_and_adds_nothing() {
        let (cx, _settings) = crate::test_context(&Events(broadcast_events()));
        let registry = Registry::start(vec![Arc::new(LibraryModule)], cx).await;
        assert!(registry.failed.is_empty());
        assert_eq!(LibraryModule.manifest().id, "library");
        assert!(registry.manifests().any(|man| man.id == "library"));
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
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            drop(listener);
            let (stop, rx) = watch::channel(false);
            let options = Options {
                home: dir.path().to_path_buf(),
                port,
                open_browser: false,
                web_dir: None,
                listen: None,
            };
            let computer = Computer {
                os: Arc::new(FakeOs::default()),
                folder: dir.path().join("downloads"),
            };
            let task = tokio::spawn(serve(options, Stop(rx), crate::modules(), computer));
            for _ in 0..500 {
                if EngineFile::read(dir.path()).is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(
                EngineFile::read(dir.path()).is_some(),
                "the engine did not start"
            );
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
