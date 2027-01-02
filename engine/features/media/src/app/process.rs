//! Bounded subprocess runner for `yt-dlp`, without a shell.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, ChildStdout, Command};

/// Why a `yt-dlp` subprocess run did not yield bounded stdout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunError {
    /// Failed to spawn or exited with a non-zero status.
    Failed,
    /// Exceeded the wall-clock time limit and was killed.
    TimedOut,
    /// Stdout exceeded the configured byte cap and was killed.
    TooLarge,
}

/// Argument list passed directly to `yt-dlp` (never through a shell); `link` is isolated after `--`.
pub(crate) fn ytdlp_args(link: &str) -> [&str; 6] {
    [
        "-J",
        "--no-exec",
        "--no-config",
        "--no-cache-dir",
        "--",
        link,
    ]
}

/// Reads from `reader` until EOF, returning `None` if `max_bytes` is exceeded or reading fails.
pub(crate) async fn read_bounded(
    mut reader: impl AsyncRead + Unpin,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0_u8; 8192];
    while let Ok(read) = reader.read(&mut buf).await {
        if read == 0 {
            return Some(out);
        }
        if out.len().saturating_add(read) > max_bytes {
            return None;
        }
        out.extend_from_slice(&buf[..read]);
    }
    None
}

async fn collect(
    child: &mut Child,
    stdout: ChildStdout,
    max_bytes: usize,
) -> Result<Vec<u8>, RunError> {
    let Some(body) = read_bounded(stdout, max_bytes).await else {
        let _ = child.kill().await;
        return Err(RunError::TooLarge);
    };
    match child.wait().await {
        Ok(status) if status.success() => Ok(body),
        _ => Err(RunError::Failed),
    }
}

/// Runs `program` with `ytdlp_args(link)` bounded by `timeout` and `max_bytes`.
pub(crate) async fn run_ytdlp(
    program: &Path,
    link: &str,
    timeout: Duration,
    max_bytes: usize,
) -> Result<Vec<u8>, RunError> {
    let mut child = Command::new(program)
        .args(ytdlp_args(link))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| RunError::Failed)?;
    let stdout = child.stdout.take().expect("stdout is piped");
    match tokio::time::timeout(timeout, collect(&mut child, stdout, max_bytes)).await {
        Ok(result) => result,
        Err(_) => {
            let _ = child.kill().await;
            Err(RunError::TimedOut)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use tokio::io::ReadBuf;

    use super::*;

    struct BrokenReader;

    impl AsyncRead for BrokenReader {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Ready(Err(io::Error::other("broken pipe")))
        }
    }

    #[tokio::test]
    async fn test_read_bounded_returns_none_on_io_error() {
        assert_eq!(read_bounded(BrokenReader, 1024).await, None);
    }
}
