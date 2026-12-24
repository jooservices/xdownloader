//! Putting a loaded file in place: its name, the partial file, the checksum and the rename.
//!
//! The file is written under another name first and only a file with the right SHA-256 gets
//! the final one, so a program that is not the one expected is never found and never started.

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::fs::{self, File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};
use xd_core::control::{Failure, Stop};
use xd_core::source::{ByteStream, SourceError};

use crate::{Tool, ToolError, catalogue};

const READ_SIZE: usize = 64 * 1024;

/// One installation: the final place of a tool and the partial file that is filled before it.
///
/// The partial file is removed when this value goes away, whatever the reason: an error, a stop
/// or a future that is dropped. After the rename there is nothing left to remove.
pub(crate) struct Install {
    folder: PathBuf,
    place: PathBuf,
    part: PathBuf,
    expected: u64,
}

impl Install {
    /// `<folder>/<name>-<version>`, with the ending programs have on this system.
    ///
    /// # Errors
    /// `disk.outside` when the name or the version could lead out of the folder.
    pub(crate) fn new(folder: &Path, tool: &Tool) -> Result<Self, ToolError> {
        if !(is_plain(tool.name) && is_plain(&tool.version)) {
            return Err(ToolError::Network(Failure::new("disk.outside")));
        }
        static PARTS: AtomicU64 = AtomicU64::new(0);
        let file = format!(
            "{}-{}{}",
            tool.name,
            tool.version,
            std::env::consts::EXE_SUFFIX
        );
        let part = format!(
            ".{file}.{}-{}.part",
            std::process::id(),
            PARTS.fetch_add(1, Ordering::Relaxed)
        );
        Ok(Self {
            folder: folder.to_owned(),
            place: folder.join(&file),
            part: folder.join(part),
            expected: catalogue::size_of(&tool.link),
        })
    }

    /// The final place of the tool.
    pub(crate) fn place(&self) -> &Path {
        &self.place
    }

    /// Whether the tool is in place and is the file with this SHA-256.
    pub(crate) async fn is_ready(&self, sha256: &str) -> bool {
        matches!(digest_of(&self.place).await, Ok(found) if found.eq_ignore_ascii_case(sha256))
    }

    /// Makes the folder and the partial file.
    ///
    /// The file must be new, so a link or a file left at that name is never written through, and
    /// nobody but the owner may change it before it has been checked.
    pub(crate) async fn open(&self) -> Result<File, ToolError> {
        self.make_part().await.map_err(|error| self.failure(&error))
    }

    async fn make_part(&self) -> io::Result<File> {
        fs::create_dir_all(&self.folder).await?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        options.open(&self.part).await
    }

    /// Writes the transfer to `sink` and returns the SHA-256 of what arrived, in hexadecimal.
    ///
    /// # Errors
    /// `tool.stopped` when `stop` comes first, the failure of the transfer, a `disk.*` code, or
    /// [`ToolError::Checksum`] at once when more bytes arrive than `tools.toml` says the file has.
    pub(crate) async fn receive(
        &self,
        mut stream: ByteStream,
        sink: &mut (dyn AsyncWrite + Unpin + Send),
        stop: &mut Stop,
    ) -> Result<String, ToolError> {
        let mut hash = Sha256::new();
        let mut written = 0_u64;
        while let Some(next) = unless_stopped(stop, stream.next()).await? {
            let chunk = next.map_err(source_failure)?;
            let size = chunk.len() as u64;
            if self.expected > 0 && written + size > self.expected {
                // The size is known: a file that is longer cannot have the SHA-256, so stop loading it.
                return Err(ToolError::Checksum);
            }
            hash.update(&chunk);
            let missing = self.expected.saturating_sub(written).max(size);
            sink.write_all(&chunk)
                .await
                .map_err(|error| disk_failure(&error, missing))?;
            written += size;
        }
        Ok(hex(hash))
    }

    /// Makes the partial file a program that may be started and gives it its final name.
    pub(crate) async fn put_in_place(&self, file: File) -> Result<(), ToolError> {
        self.seal(file).await.map_err(|error| self.failure(&error))
    }

    async fn seal(&self, mut file: File) -> io::Result<()> {
        file.flush().await?;
        file.sync_all().await?;
        drop(file);
        make_runnable(&self.part).await?;
        fs::rename(&self.part, &self.place).await
    }

    fn failure(&self, error: &io::Error) -> ToolError {
        disk_failure(error, self.expected)
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        // Nothing to remove after the rename, and a failure here must not hide the real result.
        std::fs::remove_file(&self.part).ok();
    }
}

/// A part of a file name that cannot lead out of the folder or hide itself.
fn is_plain(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('.')
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

fn hex(hash: Sha256) -> String {
    format!("{:x}", hash.finalize())
}

/// The SHA-256 of a file in hexadecimal.
async fn digest_of(path: &Path) -> io::Result<String> {
    let mut file = File::open(path).await?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0_u8; READ_SIZE];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            return Ok(hex(hash));
        }
        hash.update(&buffer[..read]);
    }
}

/// Waits for `work`, unless the stop comes first.
async fn unless_stopped<T>(stop: &mut Stop, work: impl Future<Output = T>) -> Result<T, ToolError> {
    tokio::select! {
        biased;
        () = stop.wait() => Err(ToolError::Network(Failure::new("tool.stopped"))),
        value = work => Ok(value),
    }
}

/// Waits for the answer of the server, unless the stop comes first.
pub(crate) async fn open_stream(
    stop: &mut Stop,
    opening: impl Future<Output = Result<ByteStream, SourceError>>,
) -> Result<ByteStream, ToolError> {
    unless_stopped(stop, opening).await?.map_err(source_failure)
}

fn source_failure(error: SourceError) -> ToolError {
    let failure = match error {
        SourceError::Transient { .. } => Failure::new("source.interrupted"),
        SourceError::Changed => Failure::new("source.changed"),
        SourceError::AuthRequired => Failure::new("source.sign_in"),
        SourceError::Permanent(failure) => failure,
    };
    ToolError::Network(failure)
}

/// What the disk said, as a code. `missing` is how many bytes are still needed, at least.
fn disk_failure(error: &io::Error, missing: u64) -> ToolError {
    let failure = match error.kind() {
        io::ErrorKind::PermissionDenied => Failure::new("disk.denied"),
        io::ErrorKind::NotFound => Failure::new("disk.folder_missing"),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            Failure::new("disk.full").with("missing_bytes", missing)
        }
        _ => Failure::new("disk.failed"),
    };
    ToolError::Network(failure)
}

#[cfg(unix)]
async fn make_runnable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).await
}

/// Windows decides by the ending of the name, which `Install::new` gives.
#[cfg(not(unix))]
async fn make_runnable(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use super::*;

    fn tool(name: &'static str, version: &str) -> Tool {
        Tool {
            name,
            version: version.into(),
            link: String::new(),
            sha256: String::new(),
            licence: "",
        }
    }

    fn code(error: ToolError) -> (String, Vec<(String, String)>) {
        let failure = Failure::from(error);
        (failure.code, failure.values.into_iter().collect())
    }

    #[test]
    fn test_a_plain_name_and_version_make_the_place_and_a_hidden_part_beside_it() {
        let folder = Path::new("home/tools");
        let install = Install::new(folder, &tool("ffmpeg", "n8.1.2-2+b_1")).expect("plain");
        let ending = std::env::consts::EXE_SUFFIX;
        assert_eq!(
            install.place(),
            folder.join(format!("ffmpeg-n8.1.2-2+b_1{ending}"))
        );
        assert_eq!(install.part.parent(), Some(folder));
        let part = install.part.file_name().expect("name").to_string_lossy();
        assert!(part.starts_with(&format!(".ffmpeg-n8.1.2-2+b_1{ending}.")));
        assert!(part.ends_with(".part"));
    }

    #[test]
    fn test_two_installations_never_share_a_partial_file() {
        let one = Install::new(Path::new("t"), &tool("ffmpeg", "1")).expect("plain");
        let two = Install::new(Path::new("t"), &tool("ffmpeg", "1")).expect("plain");
        assert_ne!(one.part, two.part);
        assert_eq!(one.place, two.place);
    }

    #[test]
    fn test_a_name_or_version_that_could_leave_the_folder_is_refused() {
        let bad = [
            ("ffmpeg", "../evil"),
            ("ffmpeg", "a/b"),
            ("ffmpeg", "a\\b"),
            ("ffmpeg", "a b"),
            ("ffmpeg", "a:b"),
            ("ffmpeg", ""),
            ("ffmpeg", ".hidden"),
            ("../ffmpeg", "1"),
            ("", "1"),
            (".ffmpeg", "1"),
        ];
        for (name, version) in bad {
            let refused = Install::new(Path::new("t"), &tool(name, version));
            let error = refused.err().expect("refused");
            assert_eq!(code(error), ("disk.outside".to_owned(), Vec::new()));
        }
    }

    #[test]
    fn test_the_disk_codes() {
        let cases = [
            (io::ErrorKind::PermissionDenied, "disk.denied", false),
            (io::ErrorKind::NotFound, "disk.folder_missing", false),
            (io::ErrorKind::StorageFull, "disk.full", true),
            (io::ErrorKind::QuotaExceeded, "disk.full", true),
            (io::ErrorKind::Other, "disk.failed", false),
        ];
        for (kind, expected, has_missing) in cases {
            let (found, values) = code(disk_failure(&io::Error::from(kind), 42));
            assert_eq!(found, expected, "{kind:?}");
            let expected_values = if has_missing {
                vec![("missing_bytes".to_owned(), "42".to_owned())]
            } else {
                Vec::new()
            };
            assert_eq!(values, expected_values, "{kind:?}");
        }
    }

    #[tokio::test]
    async fn test_the_partial_file_is_made_with_its_folder_and_is_empty() {
        let root = tempfile::tempdir().expect("temporary folder");
        let install =
            Install::new(&root.path().join("a").join("b"), &tool("ffmpeg", "1")).expect("plain");

        install.open().await.expect("open");

        assert_eq!(std::fs::metadata(&install.part).expect("part").len(), 0);
    }

    #[tokio::test]
    async fn test_a_partial_file_that_is_already_there_is_never_written_through() {
        let root = tempfile::tempdir().expect("temporary folder");
        let install = Install::new(root.path(), &tool("ffmpeg", "1")).expect("plain");
        std::fs::write(&install.part, b"left by another run").expect("write");

        let error = install.open().await.expect_err("the name is taken");

        assert_eq!(code(error), ("disk.failed".to_owned(), Vec::new()));
        // Dropping `install` below removes the file at the name of the part; the test only looks first.
        assert_eq!(
            std::fs::read(&install.part).expect("read"),
            b"left by another run"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_nobody_but_the_owner_may_change_the_partial_file_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().expect("temporary folder");
        let install = Install::new(root.path(), &tool("ffmpeg", "1")).expect("plain");

        install.open().await.expect("open");

        let mode = std::fs::metadata(&install.part)
            .expect("part")
            .permissions()
            .mode();
        assert_eq!(mode & 0o177, 0, "{mode:o}");
    }

    /// A sink that takes `room` bytes and then says the disk is full.
    struct Narrow {
        room: usize,
        taken: Vec<u8>,
    }

    impl AsyncWrite for Narrow {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            data: &[u8],
        ) -> Poll<io::Result<usize>> {
            if self.taken.len() + data.len() > self.room {
                return Poll::Ready(Err(io::ErrorKind::StorageFull.into()));
            }
            self.taken.extend_from_slice(data);
            Poll::Ready(Ok(data.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    fn running() -> (tokio::sync::watch::Sender<bool>, Stop) {
        let (sender, receiver) = tokio::sync::watch::channel(false);
        (sender, Stop(receiver))
    }

    fn stream_of(chunks: &[&'static [u8]]) -> ByteStream {
        let items: Vec<Result<bytes::Bytes, SourceError>> = chunks
            .iter()
            .map(|chunk| Ok(bytes::Bytes::from_static(chunk)))
            .collect();
        futures_util::stream::iter(items).boxed()
    }

    #[tokio::test]
    async fn test_a_full_disk_says_how_many_bytes_are_still_needed() {
        let mut install = Install::new(Path::new("t"), &tool("ffmpeg", "1")).expect("plain");
        install.expected = 100;
        let (_alive, mut stop) = running();
        let mut sink = Narrow {
            room: 10,
            taken: Vec::new(),
        };

        let result = install
            .receive(stream_of(&[b"0123456789", b"abcdef"]), &mut sink, &mut stop)
            .await;

        // 10 bytes were written; of the 100 expected, 90 are still needed.
        let error = result.expect_err("the disk is full");
        assert_eq!(
            code(error),
            (
                "disk.full".to_owned(),
                vec![("missing_bytes".to_owned(), "90".to_owned())]
            )
        );
        assert_eq!(sink.taken, b"0123456789");
    }

    #[tokio::test]
    async fn test_a_full_disk_needs_at_least_the_chunk_when_the_size_is_not_known() {
        let install = Install::new(Path::new("t"), &tool("ffmpeg", "1")).expect("plain");
        let (_alive, mut stop) = running();
        let mut sink = Narrow {
            room: 0,
            taken: Vec::new(),
        };

        let result = install
            .receive(stream_of(&[b"abcdef"]), &mut sink, &mut stop)
            .await;

        let error = result.expect_err("the disk is full");
        assert_eq!(
            code(error),
            (
                "disk.full".to_owned(),
                vec![("missing_bytes".to_owned(), "6".to_owned())]
            )
        );
        // The sink is only a stand-in for a file, which is flushed and closed after the data.
        sink.flush().await.expect("flush");
        sink.shutdown().await.expect("shutdown");
    }

    #[tokio::test]
    async fn test_a_file_longer_than_tools_toml_says_is_refused_at_the_first_byte_too_many() {
        let mut install = Install::new(Path::new("t"), &tool("ffmpeg", "1")).expect("plain");
        install.expected = 10;
        let (_alive, mut stop) = running();
        let mut sink = Vec::new();

        let result = install
            .receive(
                stream_of(&[b"123456", b"789012", b"never"]),
                &mut sink,
                &mut stop,
            )
            .await;

        assert_eq!(result, Err(ToolError::Checksum));
        assert_eq!(sink, b"123456", "the chunk that is too much is not written");
    }

    #[tokio::test]
    async fn test_a_file_of_exactly_the_size_of_tools_toml_is_taken() {
        let mut install = Install::new(Path::new("t"), &tool("ffmpeg", "1")).expect("plain");
        install.expected = 10;
        let (_alive, mut stop) = running();
        let mut sink = Vec::new();

        let result = install
            .receive(stream_of(&[b"123456", b"7890"]), &mut sink, &mut stop)
            .await;

        assert!(result.is_ok());
        assert_eq!(sink, b"1234567890");
    }

    #[tokio::test]
    async fn test_the_sha256_of_what_arrived_is_in_hexadecimal() {
        let install = Install::new(Path::new("t"), &tool("ffmpeg", "1")).expect("plain");
        let (_alive, mut stop) = running();
        let mut sink = Vec::new();

        let found = install
            .receive(stream_of(&[b"a", b"bc"]), &mut sink, &mut stop)
            .await;

        assert_eq!(
            found.as_deref(),
            Ok("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(sink, b"abc");
    }
}
