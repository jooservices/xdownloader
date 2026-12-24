//! The step: finds the archives, tries the passwords and keeps nothing when anything goes wrong.
use crate::fault::Fault;
use crate::kind::{Format, Member, classify};
use crate::limits::{Budget, Limits};
use crate::options::ExtractOptions;
use crate::safe::safe;
use crate::sink::{Done, Sink};
use crate::{rar, seven, zipped};
use async_trait::async_trait;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use xd_core::control::{Failure, SecretError, Stop};
use xd_core::step::{Step, StepContext, StepError};

/// JSON Schema of the options of the step.
const SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "to": { "type": "string", "description": "Folder below the folder of the archive; empty is a folder with the name of the archive" },
    "passwords": { "type": "array", "items": { "type": "string" }, "description": "References to secrets that hold passwords" },
    "delete_after": { "type": "boolean" }
  },
  "additionalProperties": false
}"#;

/// The name of unrar among the programs of others.
const UNRAR: &str = "unrar";

/// The longest time unrar may take for one archive.
const LONGEST: Duration = Duration::from_secs(2 * 60 * 60);

/// The longest name of an entry in the log.
const LONGEST_NAME: usize = 200;

/// The programs of others. The tool kit and the settings give it when it is wired: it knows whether
/// the user has agreed to a program (`PUT /tools/{name}`) and loads and checks it.
#[async_trait]
pub trait Tools: Send + Sync {
    /// The program `name`, loaded, checked and ready to start. `None`: the user has not agreed to it
    /// yet. An error is a program that cannot be had, for example `tool.checksum`.
    async fn program(&self, name: &str, stop: Stop) -> Result<Option<PathBuf>, StepError>;
}

/// The log of a download. The store of the download gives it when it is wired. An entry is a code and
/// its values, as `GET /downloads/{id}/log` shows it.
#[async_trait]
pub trait DownloadLog: Send + Sync {
    /// Adds an entry at the end of the log of the download.
    async fn write(&self, download: &str, entry: Failure);
}

/// Unpacks ZIP, 7z and RAR files, also with a password or in several parts. See the crate.
pub struct Extract {
    tools: Arc<dyn Tools>,
    log: Arc<dyn DownloadLog>,
    limits: Limits,
    timeout: Duration,
}

/// How an archive is unpacked.
enum How {
    Zip,
    Seven,
    /// With this unrar.
    Rar(PathBuf),
}

/// One archive: how it is unpacked, where it goes and how big it is packed.
struct Job {
    how: How,
    first: PathBuf,
    parts: Vec<PathBuf>,
    dest: PathBuf,
    packed: u64,
}

impl Extract {
    /// A step that asks `tools` for unrar and writes to `log`.
    pub fn new(tools: Arc<dyn Tools>, log: Arc<dyn DownloadLog>) -> Self {
        Self {
            tools,
            log,
            limits: Limits::default(),
            timeout: LONGEST,
        }
    }

    /// The same step with other limits.
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// The same step with another limit of time for unrar.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// What it takes to unpack `member`. unrar is asked for before anything is written.
    async fn job(&self, member: &Member, to: &str, cx: &StepContext<'_>) -> Result<Job, StepError> {
        let how = match member.format {
            Format::Zip => How::Zip,
            Format::SevenZ => How::Seven,
            Format::Rar => How::Rar(self.program(cx).await?),
        };
        let parts = member.parts();
        Ok(Job {
            how,
            first: member.first.clone(),
            dest: destination(member, to)?,
            packed: packed(&parts).await,
            parts,
        })
    }

    async fn program(&self, cx: &StepContext<'_>) -> Result<PathBuf, StepError> {
        self.tools
            .program(UNRAR, cx.stop.clone())
            .await?
            .ok_or_else(tool_off)
    }

    /// Unpacks one archive: without a password first, then with the saved ones, one after the other.
    async fn unpack(
        &self,
        job: &Job,
        options: &ExtractOptions,
        cx: &mut StepContext<'_>,
    ) -> Result<Done, StepError> {
        let verdict = match self.attempt(job, None, cx).await {
            Err(Fault::Data) => Err(Fault::Damaged),
            other => other,
        };
        let verdict = match verdict {
            Err(Fault::Password) => self.saved(job, options, cx).await?,
            other => other,
        };
        verdict.map_err(failure)
    }

    /// The saved passwords, one after the other, until one fits.
    async fn saved(
        &self,
        job: &Job,
        options: &ExtractOptions,
        cx: &mut StepContext<'_>,
    ) -> Result<Result<Done, Fault>, StepError> {
        let mut verdict = Err(Fault::Password);
        for password in passwords(options, cx).await? {
            verdict = match self.attempt(job, Some(&password), cx).await {
                Err(Fault::Data) => Err(Fault::Password),
                other => other,
            };
            if !matches!(verdict, Err(Fault::Password)) {
                break;
            }
        }
        Ok(verdict)
    }

    /// One try with one password, or none.
    async fn attempt(
        &self,
        job: &Job,
        password: Option<&str>,
        cx: &mut StepContext<'_>,
    ) -> Result<Done, Fault> {
        let budget = Budget::new(self.limits, job.packed);
        let sink = Sink::new(job.dest.clone(), budget, cx.stop.clone());
        let sink = match &job.how {
            How::Rar(program) => self.unrar(program, job, password, sink, cx).await?,
            how => {
                let parts = job.parts.clone();
                let password = password.map(str::to_owned);
                let zip = matches!(how, How::Zip);
                work(sink, move |sink| {
                    sink.prepare()?;
                    if zip {
                        zipped::unpack(&parts[0], password.as_deref(), sink)
                    } else {
                        seven::unpack(&parts, password.as_deref(), sink)
                    }
                })
                .await?
            }
        };
        Ok(sink.done())
    }

    /// unrar writes into the folder; what it wrote is taken in afterwards, whatever came of it.
    async fn unrar(
        &self,
        program: &Path,
        job: &Job,
        password: Option<&str>,
        sink: Sink,
        cx: &mut StepContext<'_>,
    ) -> Result<Sink, Fault> {
        let sink = work(sink, Sink::prepare).await?;
        let ran = rar::unpack(
            program,
            &job.first,
            &job.dest,
            password,
            self.timeout,
            &mut cx.stop,
        )
        .await;
        work(sink, move |sink| ran.and(sink.adopt())).await
    }

    /// The names that were left out go to the log.
    async fn tell(&self, download: &str, skipped: &[String]) {
        for entry in skipped {
            let entry = Failure::new("extract.outside").with("entry", clean(entry));
            self.log.write(download, entry).await;
        }
    }
}

#[async_trait]
impl Step for Extract {
    fn id(&self) -> &str {
        "extract"
    }

    fn options_schema(&self) -> &'static str {
        SCHEMA
    }

    async fn run(
        &self,
        files: Vec<PathBuf>,
        options: &serde_json::Value,
        mut cx: StepContext<'_>,
    ) -> Result<Vec<PathBuf>, StepError> {
        let options = ExtractOptions::deserialize(options).map_err(|_| not_started("options"))?;
        let (archives, mut result) = sort(files);
        for member in archives {
            let job = self.job(&member, &options.to, &cx).await?;
            let done = self.unpack(&job, &options, &mut cx).await?;
            self.tell(&cx.download.id, &done.skipped).await;
            result.extend(done.files);
            if options.delete_after {
                forget(&job.parts).await;
            }
        }
        Ok(result)
    }
}

/// The archives to unpack, and the files that go on as they are. A part goes with its first part:
/// when that is not in the list, the part stays a file like any other.
fn sort(files: Vec<PathBuf>) -> (Vec<Member>, Vec<PathBuf>) {
    let present: BTreeSet<PathBuf> = files.iter().cloned().collect();
    let mut archives = Vec::new();
    let mut kept = Vec::new();
    for file in files {
        match classify(&file) {
            Some(member) if member.is_first => archives.push(member),
            Some(member) if present.contains(&member.first) => {}
            _ => kept.push(file),
        }
    }
    (archives, kept)
}

/// The folder below the folder of the archive.
fn destination(member: &Member, to: &str) -> Result<PathBuf, StepError> {
    let name = if to.is_empty() {
        safe(&member.stem).unwrap_or_else(|| "extracted".to_owned())
    } else {
        safe(to).ok_or_else(|| outside(to))?
    };
    Ok(member.first.with_file_name(name))
}

/// The saved passwords, opened in the order of the options. A reference that is gone is left out.
async fn passwords(
    options: &ExtractOptions,
    cx: &StepContext<'_>,
) -> Result<Vec<String>, StepError> {
    let mut found = Vec::new();
    for reference in &options.passwords {
        match cx.secrets.open(reference).await {
            Ok(secret) => found.push(secret.0),
            Err(SecretError::Missing) => {}
            Err(error) => return Err(secret_failed(error)),
        }
    }
    Ok(found)
}

/// How many bytes the parts have together.
async fn packed(parts: &[PathBuf]) -> u64 {
    let mut total = 0;
    for part in parts {
        total += tokio::fs::metadata(part).await.map_or(0, |meta| meta.len());
    }
    total
}

/// Removes the archive and its parts after they are unpacked.
async fn forget(parts: &[PathBuf]) {
    for part in parts {
        let _ = tokio::fs::remove_file(part).await;
    }
}

/// The name of an entry for the log: no control characters, not longer than a line.
fn clean(entry: &str) -> String {
    entry
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .take(LONGEST_NAME)
        .collect()
}

/// Runs `job` on a thread that may block. When it fails, what it wrote is taken back.
async fn work<F>(mut sink: Sink, job: F) -> Result<Sink, Fault>
where
    F: FnOnce(&mut Sink) -> Result<(), Fault> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let verdict = job(&mut sink);
        if verdict.is_err() {
            sink.undo();
        }
        verdict.map(|()| sink)
    })
    .await
    .expect("the unpacking did not panic")
}

fn error(failure: Failure, retryable: bool) -> StepError {
    StepError { failure, retryable }
}

fn failure(fault: Fault) -> StepError {
    match fault {
        Fault::Password => error(Failure::new("extract.password"), false),
        Fault::Data | Fault::Damaged => error(Failure::new("extract.damaged"), false),
        Fault::TooLarge(limit) => error(
            Failure::new("extract.too_large").with("limit", limit),
            false,
        ),
        Fault::Stopped => error(Failure::new("extract.stopped"), true),
        Fault::Disk => error(Failure::new("disk.failed"), false),
        Fault::TimedOut(seconds) => error(
            Failure::new("extract.timeout").with("seconds", seconds),
            false,
        ),
        Fault::Failed(exit) => error(Failure::new("extract.failed").with("exit", exit), false),
    }
}

fn secret_failed(secret: SecretError) -> StepError {
    match secret {
        SecretError::Locked => error(Failure::new("secrets.locked"), true),
        _ => error(Failure::new("secrets.denied"), false),
    }
}

fn tool_off() -> StepError {
    error(Failure::new("tool.off").with("name", UNRAR), false)
}

fn not_started(reason: &str) -> StepError {
    error(
        Failure::new("extract.not_started").with("reason", reason),
        false,
    )
}

fn outside(entry: &str) -> StepError {
    error(Failure::new("extract.outside").with("entry", entry), false)
}
