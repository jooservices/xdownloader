//! The step: temporary name, size check, final name, size check.
use crate::{FolderTarget, Remotes, UploadKind, UploadOptions, UploadTarget};
use async_trait::async_trait;
use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
};
use xd_core::{
    control::{Failure, Stop},
    lane::Lanes,
    step::{Step, StepContext, StepError},
};

/// Sends every finished file to the place of the options and returns the files unchanged.
pub struct Upload {
    remotes: Arc<dyn Remotes>,
}
impl Upload {
    /// `remotes` opens SFTP and S3 targets.
    pub fn new(remotes: Arc<dyn Remotes>) -> Self {
        Self { remotes }
    }

    async fn target(
        &self,
        options: &UploadOptions,
        cx: &StepContext<'_>,
    ) -> Result<Arc<dyn UploadTarget>, StepError> {
        match (options.kind, &options.root, &options.remote) {
            (UploadKind::Folder, Some(root), _) => Ok(Arc::new(FolderTarget::new(root))),
            (UploadKind::Folder, None, _) => Err(give_up("root")),
            (_, _, None) => Err(give_up("remote")),
            (kind, _, Some(remote)) => {
                self.remotes
                    .open(kind, remote, cx.secrets)
                    .await
                    .map_err(|failure| StepError {
                        failure,
                        retryable: true,
                    })
            }
        }
    }
}

fn give_up(reason: &str) -> StepError {
    StepError {
        failure: Failure::new("upload.failed").with("reason", reason),
        retryable: false,
    }
}

fn retry(failure: Failure) -> StepError {
    StepError {
        failure,
        retryable: true,
    }
}

fn stopped() -> StepError {
    retry(Failure::new("upload.failed").with("reason", "stopped"))
}

fn parse(value: &serde_json::Value) -> Result<UploadOptions, StepError> {
    let options: UploadOptions =
        serde_json::from_value(value.clone()).map_err(|_| give_up("options"))?;
    let inside = Path::new(&options.folder)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    if inside {
        Ok(options)
    } else {
        Err(give_up("folder"))
    }
}

/// Remote names always use `/`, whatever the system.
fn remote_name(folder: &str, file: &Path) -> Result<String, StepError> {
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| give_up("name"))?;
    Ok(if folder.is_empty() {
        name.to_string()
    } else {
        format!("{}/{name}", folder.trim_end_matches('/'))
    })
}

/// Over the network nothing is sent while no lane is allowed.
async fn lane_ready(lanes: &dyn Lanes, mut stop: Stop) -> Result<(), StepError> {
    while lanes.allowed().is_empty() {
        tokio::select! {
            () = lanes.changed() => {}
            () = stop.wait() => return Err(stopped()),
        }
    }
    Ok(())
}

async fn size_is(target: &dyn UploadTarget, name: &str, expected: u64) -> Result<(), StepError> {
    let actual = target.size(name).await.map_err(retry)?;
    if actual == expected {
        return Ok(());
    }
    Err(retry(
        Failure::new("upload.size")
            .with("expected", expected)
            .with("actual", actual),
    ))
}

async fn send(
    target: &dyn UploadTarget,
    file: &Path,
    name: &str,
    cx: &StepContext<'_>,
) -> Result<(), StepError> {
    let length = tokio::fs::metadata(file)
        .await
        .map_err(|_| give_up("input"))?
        .len();
    let temporary = format!("{name}.part");
    target
        .put(file, &temporary, cx.lanes, cx.stop.clone())
        .await
        .map_err(retry)?;
    size_is(target, &temporary, length).await?;
    target.publish(&temporary, name).await.map_err(retry)?;
    size_is(target, name, length).await
}

#[async_trait]
impl Step for Upload {
    fn id(&self) -> &str {
        "upload"
    }

    fn options_schema(&self) -> &'static str {
        r#"{"type":"object","required":["kind"],"properties":{"kind":{"enum":["folder","sftp","s3"]},"remote":{"type":["string","null"]},"root":{"type":["string","null"]},"folder":{"type":"string"}}}"#
    }

    async fn run(
        &self,
        files: Vec<PathBuf>,
        options: &serde_json::Value,
        cx: StepContext<'_>,
    ) -> Result<Vec<PathBuf>, StepError> {
        let options = parse(options)?;
        let target = self.target(&options, &cx).await?;
        for file in &files {
            if *cx.stop.0.borrow() {
                return Err(stopped());
            }
            if options.kind != UploadKind::Folder {
                lane_ready(cx.lanes, cx.stop.clone()).await?;
            }
            let name = remote_name(&options.folder, file)?;
            send(target.as_ref(), file, &name, &cx).await?;
        }
        Ok(files)
    }
}
