//! Cases of XDWL-339 (E7.1.3): load a program of others, check its SHA-256, rename it into place.
//!
//! The bytes come from memory through the `Fetch` of the test, so no test uses a network. Only the test of AC2
//! starts a program: `tests/support/stand_in_ffmpeg.rs`, which works the same on every OS.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use xd_core::control::{Failure, Stop};
use xd_core::source::{ByteStream, SourceError};
use xd_tool_kit::{Fetch, Tool, ToolError, ensure, list};

/// What goes wrong with a transfer, in a form that can be made again for every request.
#[derive(Clone, Debug)]
enum Fault {
    Interrupted,
    Changed,
    SignIn,
    Missing,
}

impl Fault {
    fn error(&self) -> SourceError {
        match self {
            Fault::Interrupted => SourceError::Transient {
                reason: xd_core::source::TransientReason::Interrupted,
                retry_after_secs: Some(5),
            },
            Fault::Changed => SourceError::Changed,
            Fault::SignIn => SourceError::AuthRequired,
            Fault::Missing => SourceError::Permanent(Failure::new("source.missing")),
        }
    }
}

/// How a transfer ends.
#[derive(Clone, Debug)]
enum Ending {
    /// All the bytes arrive.
    Whole,
    /// The server does not open the link.
    Refused(Fault),
    /// The first half arrives, then the transfer breaks.
    Breaks(Fault),
    /// The first half arrives, then nothing for ever.
    Hangs,
    /// The request is never answered.
    Silent,
}

/// A `Fetch` that serves bytes from memory in small chunks and counts the requests.
struct Served {
    data: Vec<u8>,
    ending: Ending,
    links: Mutex<Vec<String>>,
    opened: AtomicUsize,
}

impl Served {
    fn new(data: &[u8], ending: Ending) -> Self {
        Self {
            data: data.to_vec(),
            ending,
            links: Mutex::new(Vec::new()),
            opened: AtomicUsize::new(0),
        }
    }

    fn whole(data: &[u8]) -> Self {
        Self::new(data, Ending::Whole)
    }

    fn opened(&self) -> usize {
        self.opened.load(Ordering::SeqCst)
    }

    fn links(&self) -> Vec<String> {
        self.links.lock().expect("links").clone()
    }
}

fn chunks(part: &[u8]) -> Vec<Result<Bytes, SourceError>> {
    part.chunks(7_000)
        .map(|chunk| Ok(Bytes::copy_from_slice(chunk)))
        .collect()
}

#[async_trait]
impl Fetch for Served {
    async fn open(&self, link: &str) -> Result<ByteStream, SourceError> {
        self.links.lock().expect("links").push(link.to_owned());
        self.opened.fetch_add(1, Ordering::SeqCst);
        let first_half = &self.data[..self.data.len() / 2];
        match &self.ending {
            Ending::Whole => Ok(stream::iter(chunks(&self.data)).boxed()),
            Ending::Refused(fault) => Err(fault.error()),
            Ending::Breaks(fault) => {
                let mut items = chunks(first_half);
                items.push(Err(fault.error()));
                Ok(stream::iter(items).boxed())
            }
            Ending::Hangs => Ok(stream::iter(chunks(first_half))
                .chain(stream::pending())
                .boxed()),
            Ending::Silent => std::future::pending().await,
        }
    }
}

/// The bytes of the program that stands in for ffmpeg.
fn stand_in() -> Vec<u8> {
    std::fs::read(env!("CARGO_BIN_EXE_xd-tool-stand-in")).expect("read the stand-in program")
}

/// Some bytes that are never started: a file of 100 000 bytes that is not the same all through.
fn payload() -> Vec<u8> {
    (0..100_000_u32).map(|n| (n % 251) as u8).collect()
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn ffmpeg_of_tools_toml() -> Tool {
    list()
        .into_iter()
        .find(|tool| tool.name == "ffmpeg")
        .expect("tools.toml has ffmpeg")
}

/// The ffmpeg of tools.toml, whose build is exactly `bytes`.
fn tool_for(bytes: &[u8]) -> Tool {
    Tool {
        link: "https://tools.example/ffmpeg".into(),
        sha256: sha256(bytes),
        ..ffmpeg_of_tools_toml()
    }
}

/// A stop signal that has not been given. Keep the sender alive: without it `Stop` ends at once.
fn running() -> (watch::Sender<bool>, Stop) {
    let (sender, receiver) = watch::channel(false);
    (sender, Stop(receiver))
}

/// A folder to install into: it does not exist yet, as `tools/` in a new home folder.
fn new_folder(root: &tempfile::TempDir) -> PathBuf {
    root.path().join("home").join("tools")
}

fn names(folder: &Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(folder)
        .expect("read the folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    found.sort();
    found
}

/// The name a tool gets in the folder: `ffmpeg-<version>`, with `.exe` on Windows.
fn installed_name(tool: &Tool) -> String {
    format!(
        "{}-{}{}",
        tool.name,
        tool.version,
        std::env::consts::EXE_SUFFIX
    )
}

fn code(error: &ToolError) -> &str {
    match error {
        ToolError::Network(failure) => &failure.code,
        ToolError::Checksum => "tool.checksum",
        ToolError::NotForThisSystem => "tool.no_build",
    }
}

#[tokio::test]
async fn test_a_file_with_another_sha256_is_deleted_and_never_started_ac1() {
    let bytes = payload();
    let tool = Tool {
        sha256: sha256(b"another file"),
        ..tool_for(&bytes)
    };
    let root = tempfile::tempdir().expect("temporary folder");
    let folder = new_folder(&root);
    let served = Served::whole(&bytes);
    let (_alive, stop) = running();

    let result = ensure(&tool, &folder, stop, &served).await;

    assert_eq!(result, Err(ToolError::Checksum));
    assert_eq!(served.opened(), 1, "the file was loaded and then refused");
    // A started program leaves `<name>.ran` behind, so an empty folder also means: nothing was started.
    assert_eq!(names(&folder), Vec::<String>::new());
}

#[tokio::test]
async fn test_the_right_file_is_ready_and_prints_the_version_of_tools_toml_ac2() {
    let bytes = stand_in();
    let tool = tool_for(&bytes);
    let root = tempfile::tempdir().expect("temporary folder");
    let folder = new_folder(&root);
    let served = Served::whole(&bytes);
    let (_alive, stop) = running();

    let path = ensure(&tool, &folder, stop, &served)
        .await
        .expect("the tool is ready");

    assert_eq!(path, folder.join(installed_name(&tool)));
    assert_eq!(std::fs::read(&path).expect("read the tool"), bytes);
    assert_eq!(names(&folder), vec![installed_name(&tool)]);
    assert_eq!(served.links(), vec![tool.link.clone()]);
    let printed = Command::new(&path)
        .arg("-version")
        .output()
        .expect("start the tool");
    let printed = String::from_utf8_lossy(&printed.stdout).into_owned();
    let version = ffmpeg_of_tools_toml().version;
    assert!(
        printed.starts_with(&format!("ffmpeg version {version} ")),
        "printed: {printed}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn test_the_installed_file_can_be_started_on_unix() {
    use std::os::unix::fs::PermissionsExt;
    let bytes = payload();
    let tool = tool_for(&bytes);
    let root = tempfile::tempdir().expect("temporary folder");
    let (_alive, stop) = running();

    let path = ensure(&tool, &new_folder(&root), stop, &Served::whole(&bytes))
        .await
        .expect("the tool is ready");

    let mode = std::fs::metadata(path)
        .expect("metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111, "everybody may start it: {mode:o}");
}

#[tokio::test]
async fn test_a_tool_that_is_already_there_is_not_loaded_again() {
    let bytes = payload();
    let tool = tool_for(&bytes);
    let root = tempfile::tempdir().expect("temporary folder");
    let folder = new_folder(&root);
    let served = Served::whole(&bytes);
    let (_alive, stop) = running();
    let first = ensure(&tool, &folder, stop.clone(), &served).await;

    let second = ensure(&tool, &folder, stop, &served).await;

    assert_eq!(first, second);
    assert!(first.is_ok());
    assert_eq!(served.opened(), 1);
}

#[tokio::test]
async fn test_the_sha256_may_be_written_in_capitals() {
    let bytes = payload();
    let tool = Tool {
        sha256: sha256(&bytes).to_uppercase(),
        ..tool_for(&bytes)
    };
    let root = tempfile::tempdir().expect("temporary folder");
    let folder = new_folder(&root);
    let served = Served::whole(&bytes);
    let (_alive, stop) = running();

    let loaded = ensure(&tool, &folder, stop.clone(), &served).await;
    let found = ensure(&tool, &folder, stop, &served).await;

    assert_eq!(loaded, Ok(folder.join(installed_name(&tool))));
    assert_eq!(found, loaded);
    assert_eq!(served.opened(), 1);
}

#[tokio::test]
async fn test_a_damaged_tool_is_loaded_again() {
    let bytes = payload();
    let tool = tool_for(&bytes);
    let root = tempfile::tempdir().expect("temporary folder");
    let folder = new_folder(&root);
    let served = Served::whole(&bytes);
    let (_alive, stop) = running();
    let path = ensure(&tool, &folder, stop.clone(), &served)
        .await
        .expect("the tool is ready");
    std::fs::write(&path, b"damaged").expect("damage the tool");

    let again = ensure(&tool, &folder, stop, &served).await;

    assert_eq!(again, Ok(path.clone()));
    assert_eq!(std::fs::read(path).expect("read the tool"), bytes);
    assert_eq!(served.opened(), 2);
}

#[tokio::test]
async fn test_another_version_is_kept_next_to_the_new_one() {
    let bytes = payload();
    let old = Tool {
        version: "n7.0".into(),
        ..tool_for(&bytes)
    };
    let new = tool_for(&bytes);
    let root = tempfile::tempdir().expect("temporary folder");
    let folder = new_folder(&root);
    let served = Served::whole(&bytes);
    let (_alive, stop) = running();

    ensure(&old, &folder, stop.clone(), &served)
        .await
        .expect("old");
    ensure(&new, &folder, stop, &served).await.expect("new");

    // Sorted by name, `n7.0` comes before `n8.1.2`.
    assert_eq!(
        names(&folder),
        vec![installed_name(&old), installed_name(&new)]
    );
}

#[tokio::test]
async fn test_a_system_without_a_build_is_refused_before_anything_is_loaded() {
    let bytes = payload();
    let no_link = Tool {
        link: String::new(),
        ..tool_for(&bytes)
    };
    let no_checksum = Tool {
        sha256: String::new(),
        ..tool_for(&bytes)
    };
    let root = tempfile::tempdir().expect("temporary folder");
    let folder = new_folder(&root);
    let served = Served::whole(&bytes);
    for tool in [no_link, no_checksum] {
        let (_alive, stop) = running();
        let result = ensure(&tool, &folder, stop, &served).await;
        assert_eq!(result, Err(ToolError::NotForThisSystem));
    }
    assert_eq!(served.opened(), 0);
    assert!(
        !folder.exists(),
        "nothing was made for a tool that cannot be loaded"
    );
}

#[tokio::test]
async fn test_a_failed_transfer_gives_its_code_and_leaves_nothing_behind() {
    let faults = [
        (Fault::Interrupted, "source.interrupted"),
        (Fault::Changed, "source.changed"),
        (Fault::SignIn, "source.sign_in"),
        (Fault::Missing, "source.missing"),
    ];
    let bytes = payload();
    let tool = tool_for(&bytes);
    for (fault, expected) in faults {
        for ending in [
            Ending::Refused(fault.clone()),
            Ending::Breaks(fault.clone()),
        ] {
            let root = tempfile::tempdir().expect("temporary folder");
            let folder = new_folder(&root);
            let (_alive, stop) = running();

            let result = ensure(&tool, &folder, stop, &Served::new(&bytes, ending.clone())).await;

            let error = result.expect_err("the transfer failed");
            assert_eq!(code(&error), expected, "{ending:?}");
            assert_eq!(names(&folder), Vec::<String>::new(), "{ending:?}");
        }
    }
}

#[tokio::test]
async fn test_a_stop_ends_the_transfer_and_removes_what_was_loaded() {
    let bytes = payload();
    let tool = tool_for(&bytes);
    for ending in [Ending::Hangs, Ending::Silent] {
        let root = tempfile::tempdir().expect("temporary folder");
        let folder = new_folder(&root);
        let (sender, stop) = running();
        let served = Served::new(&bytes, ending.clone());
        let stopper = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            sender.send(true).expect("stop");
        };

        let (result, ()) = tokio::join!(ensure(&tool, &folder, stop, &served), stopper);

        assert_eq!(
            result,
            Err(ToolError::Network(Failure::new("tool.stopped"))),
            "{ending:?}"
        );
        assert_eq!(names(&folder), Vec::<String>::new(), "{ending:?}");
    }
}

#[tokio::test]
async fn test_a_stop_given_before_the_start_loads_nothing() {
    let bytes = payload();
    let tool = tool_for(&bytes);
    let root = tempfile::tempdir().expect("temporary folder");
    let folder = new_folder(&root);
    let served = Served::whole(&bytes);
    let (sender, stop) = running();
    sender.send(true).expect("stop");

    let result = ensure(&tool, &folder, stop, &served).await;

    assert_eq!(
        result,
        Err(ToolError::Network(Failure::new("tool.stopped")))
    );
    assert_eq!(served.opened(), 0);
    assert_eq!(names(&folder), Vec::<String>::new());
}

#[tokio::test]
async fn test_a_name_that_leaves_the_folder_is_refused() {
    let bytes = payload();
    let root = tempfile::tempdir().expect("temporary folder");
    let folder = new_folder(&root);
    let served = Served::whole(&bytes);
    for version in ["../evil", "a/b", "a\\b", "", ".hidden"] {
        let tool = Tool {
            version: version.into(),
            ..tool_for(&bytes)
        };
        let (_alive, stop) = running();
        let result = ensure(&tool, &folder, stop, &served).await;
        assert_eq!(
            result,
            Err(ToolError::Network(Failure::new("disk.outside"))),
            "{version:?}"
        );
    }
    assert_eq!(served.opened(), 0);
    assert!(!root.path().join("evil").exists());
}

#[tokio::test]
async fn test_a_folder_that_cannot_be_made_gives_a_disk_code() {
    let bytes = payload();
    let tool = tool_for(&bytes);
    let root = tempfile::tempdir().expect("temporary folder");
    let blocker = root.path().join("blocker");
    std::fs::write(&blocker, b"a file, not a folder").expect("write the blocker");
    let served = Served::whole(&bytes);
    let (_alive, stop) = running();

    let result = ensure(&tool, &blocker.join("tools"), stop, &served).await;

    let error = result.expect_err("no folder");
    assert!(code(&error).starts_with("disk."), "{error:?}");
    assert_eq!(served.opened(), 0);
}

#[tokio::test]
async fn test_a_name_that_is_taken_by_a_folder_gives_a_disk_code_and_leaves_no_part() {
    let bytes = payload();
    let tool = tool_for(&bytes);
    let root = tempfile::tempdir().expect("temporary folder");
    let folder = new_folder(&root);
    let taken = folder.join(installed_name(&tool));
    std::fs::create_dir_all(&taken).expect("make the folder in the way");
    let (_alive, stop) = running();

    let result = ensure(&tool, &folder, stop, &Served::whole(&bytes)).await;

    let error = result.expect_err("the name is taken");
    assert!(code(&error).starts_with("disk."), "{error:?}");
    assert_eq!(names(&folder), vec![installed_name(&tool)]);
}
