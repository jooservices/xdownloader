//! A folder of this computer, also a mounted NAS.
use crate::UploadTarget;
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::watch,
};
use xd_core::{
    control::{Failure, Stop},
    lane::Lanes,
};

const CHUNK: usize = 1024 * 1024;

/// Sends into a folder. A name that leaves the folder is refused.
pub struct FolderTarget {
    root: PathBuf,
}
impl FolderTarget {
    /// The folder everything goes below.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn path(&self, name: &str) -> Result<PathBuf, Failure> {
        let relative = Path::new(name);
        let inside = relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        if !inside {
            return Err(failed("name"));
        }
        Ok(self.root.join(relative))
    }
}

fn failed(reason: &str) -> Failure {
    Failure::new("upload.failed").with("reason", reason)
}

fn broken(_: std::io::Error) -> Failure {
    failed("io")
}

async fn copy(from: &Path, to: &Path, stop: &Stop) -> Result<String, Failure> {
    let input = tokio::fs::File::open(from).await.map_err(broken)?;
    let output = tokio::fs::File::create(to).await.map_err(broken)?;
    copy_hashed(input, output, stop).await
}

/// Copies and returns the SHA-256 of what was written; ends at the stop between two chunks.
async fn copy_hashed(
    mut input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
    stop: &Stop,
) -> Result<String, Failure> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; CHUNK];
    loop {
        if *stop.0.borrow() {
            return Err(failed("stopped"));
        }
        let read = input.read(&mut buffer).await.map_err(broken)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
        output.write_all(&buffer[..read]).await.map_err(broken)?;
    }
    output.flush().await.map_err(broken)?;
    Ok(format!("{:x}", hash.finalize()))
}

async fn checksum(path: &Path) -> Result<String, Failure> {
    let input = tokio::fs::File::open(path).await.map_err(broken)?;
    copy_hashed(input, tokio::io::sink(), &Stop(watch::channel(false).1)).await
}

/// The file on the disk must hold what was sent.
pub(crate) async fn confirm(sent: &str, path: &Path) -> Result<(), Failure> {
    if checksum(path).await? == sent {
        return Ok(());
    }
    Err(failed("checksum"))
}

#[async_trait]
impl UploadTarget for FolderTarget {
    async fn put(
        &self,
        file: &Path,
        temporary: &str,
        _lanes: &dyn Lanes,
        stop: Stop,
    ) -> Result<(), Failure> {
        let to = self.path(temporary)?;
        if let Some(parent) = to.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(broken)?;
        }
        let sent = copy(file, &to, &stop).await?;
        confirm(&sent, &to).await
    }

    async fn publish(&self, temporary: &str, name: &str) -> Result<(), Failure> {
        let to = self.path(name)?;
        tokio::fs::rename(self.path(temporary)?, to)
            .await
            .map_err(broken)
    }

    async fn size(&self, name: &str) -> Result<u64, Failure> {
        let meta = tokio::fs::metadata(self.path(name)?)
            .await
            .map_err(broken)?;
        Ok(meta.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_confirm_refuses_another_checksum() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bin");
        std::fs::write(&path, b"abc").unwrap();
        let right = checksum(&path).await.unwrap();
        assert!(confirm(&right, &path).await.is_ok());
        assert!(confirm("0", &dir.path().join("none")).await.is_err());
        let error = confirm("0000", &path).await.unwrap_err();
        assert_eq!(error.code, "upload.failed");
        assert_eq!(error.values["reason"], "checksum");
    }

    struct Broken;
    impl AsyncRead for Broken {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            _: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Err(std::io::Error::other("read")))
        }
    }
    impl AsyncWrite for Broken {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            _: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            std::task::Poll::Ready(Err(std::io::Error::other("write")))
        }
        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Err(std::io::Error::other("flush")))
        }
        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn test_copy_reports_a_broken_reader_writer_and_flush() {
        let stop = Stop(watch::channel(false).1);
        assert!(copy_hashed(Broken, tokio::io::sink(), &stop).await.is_err());
        assert!(copy_hashed(&b"abc"[..], Broken, &stop).await.is_err());
        assert!(copy_hashed(&b""[..], Broken, &stop).await.is_err());
        Broken.shutdown().await.unwrap();
    }
}
