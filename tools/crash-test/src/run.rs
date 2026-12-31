//! One run: start the engine, add the download, kill the engine, start it again, check the file.
use std::fmt::Write as _;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::json;
use sha2::{Digest, Sha256};

use crate::args::Args;
use crate::engine::{self, Engine, Setup};
use crate::fail::{Failure, failed, show};
use crate::kill_at;
use crate::source::Source;

/// The name of the file on the server, and so in the download folder.
const NAME: &str = "crash.bin";

/// What every run has in common.
pub struct Job<'a> {
    pub args: &'a Args,
    pub program: PathBuf,
    pub source: &'a Source,
}

/// The folder of a run; a run that fails stays there with its logs.
pub fn folder(keep: &Path, run: u32) -> PathBuf {
    keep.join(format!("run-{run}"))
}

fn prepare(job: &Job, dir: &Path) -> Result<Setup, String> {
    std::fs::remove_dir_all(dir).unwrap_or_default();
    let home = dir.join("home");
    std::fs::create_dir_all(&home).map_err(failed("cannot make the folder of the run"))?;
    Ok(Setup {
        program: job.program.clone(),
        home,
        user: dir.join("user"),
        log: dir.join("engine.log"),
    })
}

/// Adds the download and returns its id.
fn add(job: &Job, engine: &Engine) -> Result<String, String> {
    let url = format!("http://127.0.0.1:{}/{NAME}", job.source.port);
    let plan = json!({"connections": job.args.connections});
    let body = json!({"url": url, "desired_state": "running", "plan": plan});
    let (status, item) = engine.call("POST", "/downloads", Some(&body))?;
    let id = item["id"].as_str().map(str::to_owned);
    match (status, id) {
        (201, Some(id)) => Ok(id),
        (status, _) => Err(format!("the engine refused the download: status {status}")),
    }
}

/// Waits until the download is complete; a failed download or a late one breaks the promise.
fn finished(engine: &Engine, id: &str, wait: Duration) -> Result<(), String> {
    let begin = Instant::now();
    while begin.elapsed() < wait {
        let seen = engine.call("GET", &format!("/downloads/{id}"), None);
        let (state, code) = match &seen {
            Ok((200, item)) => (item["state"].as_str(), item["failure"]["code"].as_str()),
            _ => (None, None),
        };
        match state {
            Some("completed") => return Ok(()),
            Some("failed") => {
                return Err(format!(
                    "the download failed: {}",
                    code.unwrap_or("no code")
                ));
            }
            _ => sleep(Duration::from_millis(100)),
        }
    }
    Err("the download did not end in time".to_owned())
}

fn sha256_of(path: &Path) -> Result<[u8; 32], String> {
    let mut file = std::fs::File::open(path).map_err(failed("the file is missing"))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 20];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(failed("the file cannot be read"))?;
        hash.update(&buffer[..read]);
        if read == 0 {
            return Ok(hash.finalize().into());
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02x}").unwrap_or_default();
        text
    })
}

fn check(job: &Job, dir: &Path) -> Result<(), String> {
    // A file of an unknown type is sorted into the category "Khác".
    let path = dir.join("user").join("Downloads").join("Khác").join(NAME);
    let found = sha256_of(&path)?;
    if found == job.source.sha256 {
        return Ok(());
    }
    Err(format!(
        "the SHA-256 of the file is {}, it should be {}",
        hex(&found),
        hex(&job.source.sha256)
    ))
}

/// The first engine: add the download and let it run until the moment of the kill. The engine is
/// killed when it is dropped, without a warning: SIGKILL on Linux and macOS, TerminateProcess on
/// Windows.
fn until_kill(job: &Job, setup: &Setup, run: u32) -> Result<String, String> {
    let engine = engine::start(setup, job.args.wait)?;
    let id = add(job, &engine)?;
    let at = kill_at(job.args.seed, run, job.args.longest);
    println!("run {run}: kill at {} ms", at.as_millis());
    sleep(at);
    Ok(id)
}

/// The second engine: it must bring the download to its end.
fn after_kill(job: &Job, setup: &Setup, id: &str) -> Result<(), String> {
    let engine = engine::start(setup, job.args.wait)?;
    finished(&engine, id, job.args.wait)
}

/// One run. The folder of the run is removed when the file is right.
pub fn one(job: &Job, run: u32) -> Result<(), Failure> {
    let dir = folder(&job.args.keep, run);
    let setup = prepare(job, &dir).map_err(Failure::Setup)?;
    let id = until_kill(job, &setup, run).map_err(Failure::Setup)?;
    after_kill(job, &setup, &id).map_err(Failure::Promise)?;
    check(job, &dir).map_err(Failure::Promise)?;
    std::fs::remove_dir_all(&dir)
        .map_err(failed("cannot remove the folder of the run"))
        .map_err(Failure::Setup)?;
    println!("run {run}: the file is right ({})", show(&dir));
    Ok(())
}
