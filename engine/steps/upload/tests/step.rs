//! The step with a folder, and with in-memory targets that stand in for SFTP and S3 (no network).
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, watch};
use xd_core::{
    control::{
        Desired, Failure, Plan, Secret, SecretError, Secrets, Snapshot, State, Stop, Target,
    },
    lane::{Endpoint, Lane, LaneError, Lanes, Stream},
    source::Request,
    step::{Step, StepContext, StepError},
};
use xd_step_upload::{FolderTarget, Remotes, Upload, UploadKind, UploadTarget};
use xd_test_kit::step_suite::{Fixture, step_suite};

const MB100: usize = 100_000_000;

struct NoSecrets;
#[async_trait]
impl Secrets for NoSecrets {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        Err(SecretError::Missing)
    }
    async fn put(&self, _: &str, _: Secret) -> Result<String, SecretError> {
        Err(SecretError::Missing)
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Err(SecretError::Missing)
    }
}

struct Direct;
#[async_trait]
impl Lane for Direct {
    fn id(&self) -> &str {
        "direct"
    }
    async fn lookup(&self, _: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
        Ok(None)
    }
    async fn connect(&self, _: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Refused)
    }
}

/// Lanes that are open, or closed until `open` is called.
struct Gate {
    open: AtomicBool,
    changed: Notify,
}
impl Gate {
    fn new(open: bool) -> Arc<Self> {
        Arc::new(Self {
            open: AtomicBool::new(open),
            changed: Notify::new(),
        })
    }
    fn open(&self) {
        self.open.store(true, Ordering::SeqCst);
        self.changed.notify_one();
    }
}
#[async_trait]
impl Lanes for Gate {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        if self.open.load(Ordering::SeqCst) {
            vec![Arc::new(Direct)]
        } else {
            Vec::new()
        }
    }
    async fn changed(&self) {
        self.changed.notified().await;
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    BreakAtHalf,
    ShortFile,
    ShortFinal,
    PublishFails,
    SizeFails,
}

/// A server without a disk: names to bytes. It has no rename of its own, like S3: `publish` makes the object visible.
struct Memory {
    objects: Mutex<HashMap<String, Vec<u8>>>,
    fault: Mutex<Fault>,
}
impl Memory {
    fn new(fault: Fault) -> Arc<Self> {
        Arc::new(Self {
            objects: Mutex::default(),
            fault: Mutex::new(fault),
        })
    }
    fn set(&self, fault: Fault) {
        *self.fault.lock().unwrap() = fault;
    }
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.objects.lock().unwrap().keys().cloned().collect();
        names.sort();
        names
    }
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        self.objects.lock().unwrap().get(name).cloned()
    }
    fn fault(&self) -> Fault {
        *self.fault.lock().unwrap()
    }
}
#[async_trait]
impl UploadTarget for Memory {
    async fn put(
        &self,
        file: &Path,
        temporary: &str,
        _: &dyn Lanes,
        _: Stop,
    ) -> Result<(), Failure> {
        let mut bytes = std::fs::read(file).unwrap();
        if self.fault() == Fault::BreakAtHalf {
            bytes.truncate(bytes.len() / 2);
            self.objects.lock().unwrap().insert(temporary.into(), bytes);
            return Err(Failure::new("upload.failed").with("reason", "break"));
        }
        self.objects.lock().unwrap().insert(temporary.into(), bytes);
        Ok(())
    }
    async fn publish(&self, temporary: &str, name: &str) -> Result<(), Failure> {
        if self.fault() == Fault::PublishFails {
            return Err(Failure::new("upload.failed"));
        }
        let mut objects = self.objects.lock().unwrap();
        let bytes = objects.remove(temporary).unwrap();
        objects.insert(name.into(), bytes);
        Ok(())
    }
    async fn size(&self, name: &str) -> Result<u64, Failure> {
        let fault = self.fault();
        if fault == Fault::SizeFails {
            return Err(Failure::new("upload.failed"));
        }
        let length = self.get(name).map_or(0, |bytes| bytes.len() as u64);
        let lie = (fault == Fault::ShortFile && name.ends_with(".part"))
            || (fault == Fault::ShortFinal && !name.ends_with(".part"));
        Ok(if lie { length - 1 } else { length })
    }
}

struct Server {
    memory: Arc<Memory>,
    refuse: bool,
    seen: Mutex<Vec<(UploadKind, String)>>,
}
#[async_trait]
impl Remotes for Server {
    async fn open(
        &self,
        kind: UploadKind,
        remote: &str,
        _: &dyn Secrets,
    ) -> Result<Arc<dyn UploadTarget>, Failure> {
        self.seen.lock().unwrap().push((kind, remote.into()));
        if self.refuse {
            return Err(Failure::new("upload.failed").with("reason", "remote"));
        }
        Ok(self.memory.clone())
    }
}

fn server(fault: Fault) -> Arc<Server> {
    Arc::new(Server {
        memory: Memory::new(fault),
        refuse: false,
        seen: Mutex::default(),
    })
}

fn download() -> Snapshot {
    Snapshot {
        name: "movie.mkv".into(),
        id: "dl_11111111111111111111111111".into(),
        target: Target::default(),
        request: Request::default(),
        desired: Desired::Running,
        state: State::Completed,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        by: "cli".into(),
        owner: "viet".into(),
        group: None,
        plan: Plan::default(),
        failure: None,
        added_at: 5,
        revision: 2,
    }
}

async fn run_with(
    upload: &Upload,
    files: Vec<PathBuf>,
    options: serde_json::Value,
    lanes: &dyn Lanes,
    stop: Stop,
) -> Result<Vec<PathBuf>, StepError> {
    let snapshot = download();
    let cx = StepContext {
        download: &snapshot,
        secrets: &NoSecrets,
        lanes,
        stop,
    };
    upload.run(files, &options, cx).await
}

fn idle() -> (watch::Sender<bool>, Stop) {
    let (tx, rx) = watch::channel(false);
    (tx, Stop(rx))
}

async fn run(
    upload: &Upload,
    files: Vec<PathBuf>,
    options: serde_json::Value,
) -> Result<Vec<PathBuf>, StepError> {
    let (_keep, stop) = idle();
    run_with(upload, files, options, Gate::new(true).as_ref(), stop).await
}

fn code(result: Result<Vec<PathBuf>, StepError>) -> (String, bool) {
    let error = result.unwrap_err();
    (error.failure.code, error.retryable)
}

fn upload(server: &Arc<Server>) -> Upload {
    Upload::new(server.clone())
}

fn pattern(length: usize) -> Vec<u8> {
    (0..length).map(|i| (i % 251) as u8).collect()
}

fn sha(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

fn source(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn folder_options(root: &Path, folder: &str) -> serde_json::Value {
    serde_json::json!({"kind": "folder", "root": root.to_string_lossy(), "folder": folder})
}

fn remote_options(kind: &str) -> serde_json::Value {
    serde_json::json!({"kind": kind, "remote": "nas-1", "folder": "movies"})
}

#[tokio::test]
async fn test_ac2_folder_confirms_size_and_checksum_of_100_mb() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let bytes = pattern(MB100);
    let file = source(dir.path(), "big.bin", &bytes);
    let step = upload(&server(Fault::None));
    let done = run(&step, vec![file.clone()], folder_options(out.path(), "a/b")).await;
    assert_eq!(done.unwrap(), vec![file]);
    let sent = std::fs::read(out.path().join("a/b/big.bin")).unwrap();
    assert_eq!(sha(&sent), sha(&bytes));
    assert!(!out.path().join("a/b/big.bin.part").exists());
}

#[tokio::test]
async fn test_ac2_sftp_and_s3_confirm_size_and_checksum_of_100_mb() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = pattern(MB100);
    let file = source(dir.path(), "big.bin", &bytes);
    for kind in ["sftp", "s3"] {
        let server = server(Fault::None);
        run(&upload(&server), vec![file.clone()], remote_options(kind))
            .await
            .unwrap();
        let sent = server.memory.get("movies/big.bin").unwrap();
        assert_eq!(sha(&sent), sha(&bytes), "{kind}");
        assert_eq!(server.memory.names(), vec!["movies/big.bin"]);
        let wanted = if kind == "sftp" {
            UploadKind::Sftp
        } else {
            UploadKind::S3
        };
        assert_eq!(
            *server.seen.lock().unwrap(),
            vec![(wanted, "nas-1".to_string())]
        );
    }
}

#[tokio::test]
async fn test_ac1_break_at_half_leaves_no_final_name_and_next_run_completes() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = pattern(1_000_000);
    let file = source(dir.path(), "movie.bin", &bytes);
    let server = server(Fault::BreakAtHalf);
    let step = upload(&server);
    let first = run(&step, vec![file.clone()], remote_options("s3")).await;
    assert_eq!(code(first), ("upload.failed".into(), true));
    assert_eq!(server.memory.names(), vec!["movies/movie.bin.part"]);
    assert!(server.memory.get("movies/movie.bin").is_none());
    server.memory.set(Fault::None);
    run(&step, vec![file], remote_options("s3")).await.unwrap();
    assert_eq!(server.memory.names(), vec!["movies/movie.bin"]);
    assert_eq!(server.memory.get("movies/movie.bin").unwrap(), bytes);
}

#[tokio::test]
async fn test_ac1_folder_stopped_at_the_start_leaves_no_final_name() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let file = source(dir.path(), "a.bin", &pattern(3_000_000));
    let (_tx, rx) = watch::channel(true);
    let target = FolderTarget::new(out.path());
    let lanes = Gate::new(true);
    let error = target
        .put(&file, "a.bin.part", lanes.as_ref(), Stop(rx))
        .await
        .unwrap_err();
    assert_eq!(error.values["reason"], "stopped");
    assert!(!out.path().join("a.bin").exists());
    target
        .put(&file, "a.bin.part", lanes.as_ref(), idle().1)
        .await
        .unwrap();
    target.publish("a.bin.part", "a.bin").await.unwrap();
    assert_eq!(target.size("a.bin").await.unwrap(), 3_000_000);
}

#[tokio::test]
async fn test_stop_before_a_file_ends_the_step_for_later() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let file = source(dir.path(), "a.bin", b"abc");
    let (_tx, rx) = watch::channel(true);
    let step = upload(&server(Fault::None));
    let lanes = Gate::new(true);
    let result = run_with(
        &step,
        vec![file],
        folder_options(out.path(), ""),
        lanes.as_ref(),
        Stop(rx),
    )
    .await;
    assert_eq!(code(result), ("upload.failed".into(), true));
    assert!(std::fs::read_dir(out.path()).unwrap().next().is_none());
}

#[tokio::test]
async fn test_no_allowed_lane_waits_then_sends() {
    let dir = tempfile::tempdir().unwrap();
    let file = source(dir.path(), "a.bin", b"abc");
    let server = server(Fault::None);
    let step = upload(&server);
    let gate = Gate::new(false);
    let (_tx, stop) = idle();
    let waiting = run_with(
        &step,
        vec![file],
        remote_options("sftp"),
        gate.as_ref(),
        stop,
    );
    tokio::pin!(waiting);
    let early = tokio::time::timeout(Duration::from_millis(100), &mut waiting).await;
    assert!(early.is_err());
    assert!(server.memory.names().is_empty());
    gate.open();
    waiting.await.unwrap();
    assert_eq!(server.memory.names(), vec!["movies/a.bin"]);
}

#[tokio::test]
async fn test_no_allowed_lane_and_stop_ends_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let file = source(dir.path(), "a.bin", b"abc");
    let step = upload(&server(Fault::None));
    let gate = Gate::new(false);
    let (tx, stop) = idle();
    let waiting = run_with(&step, vec![file], remote_options("s3"), gate.as_ref(), stop);
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut waiting)
            .await
            .is_err()
    );
    tx.send(true).unwrap();
    assert_eq!(code(waiting.await), ("upload.failed".into(), true));
}

#[tokio::test]
async fn test_size_and_publish_faults_fail_with_their_codes() {
    let dir = tempfile::tempdir().unwrap();
    let file = source(dir.path(), "a.bin", b"abcdef");
    for (fault, wanted) in [
        (Fault::ShortFile, "upload.size"),
        (Fault::ShortFinal, "upload.size"),
        (Fault::PublishFails, "upload.failed"),
        (Fault::SizeFails, "upload.failed"),
    ] {
        let step = upload(&server(fault));
        let result = run(&step, vec![file.clone()], remote_options("s3")).await;
        assert_eq!(code(result), (wanted.into(), true));
    }
    let step = upload(&server(Fault::ShortFile));
    let error = run(&step, vec![file], remote_options("s3"))
        .await
        .unwrap_err();
    assert_eq!(error.failure.values["expected"], "6");
    assert_eq!(error.failure.values["actual"], "5");
}

#[tokio::test]
async fn test_wrong_options_are_refused_without_retry() {
    let dir = tempfile::tempdir().unwrap();
    let file = source(dir.path(), "a.bin", b"abc");
    let step = upload(&server(Fault::None));
    let cases = [
        serde_json::json!({"kind": "ftp"}),
        serde_json::json!({"kind": "folder"}),
        serde_json::json!({"kind": "s3"}),
        serde_json::json!({"kind": "folder", "root": "x", "folder": "../up"}),
        serde_json::json!({"kind": "s3", "remote": "r", "folder": "/abs"}),
    ];
    for options in cases {
        let result = run(&step, vec![file.clone()], options).await;
        assert_eq!(code(result), ("upload.failed".into(), false));
    }
}

#[tokio::test]
async fn test_remote_that_cannot_be_opened_fails_for_later() {
    let dir = tempfile::tempdir().unwrap();
    let file = source(dir.path(), "a.bin", b"abc");
    let refusing = Arc::new(Server {
        memory: Memory::new(Fault::None),
        refuse: true,
        seen: Mutex::default(),
    });
    let result = run(&upload(&refusing), vec![file], remote_options("s3")).await;
    assert_eq!(code(result), ("upload.failed".into(), true));
}

#[tokio::test]
async fn test_missing_input_and_nameless_input_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let step = upload(&server(Fault::None));
    let missing = dir.path().join("gone.bin");
    let result = run(&step, vec![missing], remote_options("s3")).await;
    assert_eq!(code(result), ("upload.failed".into(), false));
    let result = run(&step, vec![PathBuf::from("/")], remote_options("s3")).await;
    assert_eq!(code(result), ("upload.failed".into(), false));
}

#[tokio::test]
async fn test_folder_with_trailing_slash_and_no_files() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let file = source(dir.path(), "a.bin", b"abc");
    let step = upload(&server(Fault::None));
    run(&step, vec![file], folder_options(out.path(), "x/"))
        .await
        .unwrap();
    assert_eq!(std::fs::read(out.path().join("x/a.bin")).unwrap(), b"abc");
    assert!(
        run(&step, Vec::new(), folder_options(out.path(), ""))
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn test_folder_target_refuses_names_outside_and_reports_io_faults() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let file = source(dir.path(), "a.bin", b"abc");
    let target = FolderTarget::new(out.path());
    let lanes = Gate::new(true);
    let put = |name: &'static str, from: PathBuf| {
        let target = &target;
        let lanes = lanes.clone();
        async move { target.put(&from, name, lanes.as_ref(), idle().1).await }
    };
    assert!(put("../out.part", file.clone()).await.is_err());
    assert!(put("x.part", dir.path().join("none")).await.is_err());
    std::fs::create_dir(out.path().join("dir.part")).unwrap();
    assert!(put("dir.part", file.clone()).await.is_err());
    std::fs::write(out.path().join("plain"), b"x").unwrap();
    assert!(put("plain/inside.part", file).await.is_err());
    assert!(target.publish("missing.part", "m").await.is_err());
    assert!(target.publish("a", "../b").await.is_err());
    assert!(target.size("missing").await.is_err());
}

#[tokio::test]
async fn test_shared_step_suite() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let file = source(dir.path(), "a.bin", b"abc");
    let good = Fixture {
        files: vec![file.clone()],
        options: folder_options(out.path(), ""),
        expect: Ok(vec![file.clone()]),
    };
    let bad = Fixture {
        files: vec![file],
        options: serde_json::json!({"kind": "folder"}),
        expect: Err("upload.failed"),
    };
    step_suite(Arc::new(upload(&server(Fault::None))), good, bad).await;
}

#[test]
fn test_id_and_schema() {
    let step = upload(&server(Fault::None));
    assert_eq!(step.id(), "upload");
    let schema: serde_json::Value = serde_json::from_str(step.options_schema()).unwrap();
    assert_eq!(schema["required"][0], "kind");
}
