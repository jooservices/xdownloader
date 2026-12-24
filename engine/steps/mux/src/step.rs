//! The step: asks for ffmpeg, joins the parts and keeps them when anything goes wrong.
use crate::format::{Choice, choose};
use crate::process::{self, How};
use crate::{MuxOptions, arguments, cut, name, private};
use async_trait::async_trait;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use xd_core::control::{Failure, Stop};
use xd_core::step::{Step, StepContext, StepError};

/// The longest time ffmpeg may take for one result.
pub const LONGEST: Duration = Duration::from_secs(2 * 60 * 60);

/// JSON Schema of the options of the step.
const SCHEMA: &str = r#"{
  "type": "object",
  "required": ["to"],
  "properties": {
    "video": { "type": ["string", "null"], "description": "Full path of the part with the picture" },
    "audio": { "type": ["string", "null"], "description": "Full path of the part with the sound" },
    "to": { "enum": ["mp4", "mkv"] },
    "codecs": {
      "type": "object",
      "properties": {
        "video": { "type": ["string", "null"] },
        "audio": { "type": ["string", "null"] }
      },
      "additionalProperties": false
    },
    "cover": { "type": ["string", "null"], "description": "Full path of a file; ffmpeg takes it as the cover" },
    "metadata": { "type": ["string", "null"], "description": "Full path of a file of metadata (FFMETADATA1) with title and chapters" },
    "cut": {
      "type": ["object", "null"],
      "required": ["start", "end"],
      "properties": { "start": { "type": "number" }, "end": { "type": "number" } },
      "description": "Seconds; filled by XDWL-349"
    },
    "remove": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["start", "end"],
        "properties": { "start": { "type": "number" }, "end": { "type": "number" } }
      },
      "description": "Seconds; parts to leave out"
    }
  },
  "additionalProperties": false
}"#;

/// The name of ffmpeg among the programs of others.
const FFMPEG: &str = "ffmpeg";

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

/// Joins picture and sound into one MP4 or MKV, or makes MP3 of sound alone.
///
/// Nothing is encoded again, except sound that is made into MP3. The parts are never deleted or
/// changed: the result is a new file next to the part with the picture, and it takes the place of the
/// parts in the list of files that goes on. The name of the result is reserved before ffmpeg starts,
/// so no file of somebody else is taken; when ffmpeg fails, the reserved file is removed.
///
/// Failures: `tool.off` (`name`) when the user has not agreed to ffmpeg, `mux.failed` (`exit`, `-1`
/// when there is no code or ffmpeg did not start), `mux.timeout` (`seconds`), `mux.stopped` when the
/// engine ends while ffmpeg runs, `mux.not_started` (`reason`: `options` or `relative`),
/// `file.no_free_name` and `disk.failed`. A cover that is not there is left out and the log says
/// `media.no_cover`. After a failure of ffmpeg its last 20 lines are in the log,
/// each as an entry `mux.output` with the value `line`, and links, cookies and the names of the files
/// are hidden. When MKV is taken in place of the MP4 the user chose, the log says
/// `mux.container_changed` (`from`, `to`, `codec`).
pub struct Mux {
    tools: Arc<dyn Tools>,
    log: Arc<dyn DownloadLog>,
    limit: Duration,
}

impl Mux {
    /// A step that asks `tools` for ffmpeg and writes to `log`; ffmpeg may take [`LONGEST`].
    pub fn new(tools: Arc<dyn Tools>, log: Arc<dyn DownloadLog>) -> Self {
        Self {
            tools,
            log,
            limit: LONGEST,
        }
    }

    /// The same step with another limit of time.
    pub fn with_limit(mut self, limit: Duration) -> Self {
        self.limit = limit;
        self
    }

    async fn ffmpeg(&self, stop: &Stop) -> Result<PathBuf, StepError> {
        self.tools
            .program(FFMPEG, stop.clone())
            .await?
            .ok_or_else(tool_off)
    }

    /// Tells the user that MKV was taken in place of MP4.
    async fn tell(&self, download: &str, choice: &Choice) {
        if let Some(codec) = &choice.misfit {
            self.log.write(download, container_changed(codec)).await;
        }
    }

    /// The last lines of ffmpeg go to the log, without private data.
    async fn report(&self, download: &str, tail: &[String], files: &[&Path]) {
        for line in tail {
            let entry = Failure::new("mux.output").with("line", private::line(line, files));
            self.log.write(download, entry).await;
        }
    }

    /// Runs ffmpeg once with the lists it needs. The lists are removed afterwards, and when ffmpeg
    /// does not end well the result, which is unfinished and was made by this step, is removed too.
    async fn join(
        &self,
        program: &Path,
        options: &MuxOptions,
        out: &Path,
        cx: &mut StepContext<'_>,
    ) -> Result<(), StepError> {
        let lists = cut::lists(options, out);
        let verdict = match cut::write(&lists).await {
            Ok(()) => self.start(program, options, out, &lists, cx).await,
            Err(error) => Err(error),
        };
        cut::forget(&lists).await;
        if verdict.is_err() {
            let _ = tokio::fs::remove_file(out).await;
        }
        verdict
    }

    /// Starts ffmpeg. When it does not end well, its words are in the log.
    async fn start(
        &self,
        program: &Path,
        options: &MuxOptions,
        out: &Path,
        lists: &[(PathBuf, String)],
        cx: &mut StepContext<'_>,
    ) -> Result<(), StepError> {
        let args = arguments(options, out);
        let ended = process::run(program, &args, self.limit, &mut cx.stop).await;
        let verdict = judge(&ended.how, self.limit);
        if verdict.is_err() {
            let mut files: Vec<&Path> = vec![out];
            files.extend(lists.iter().map(|(path, _)| path.as_path()));
            files.extend(options.video.as_deref());
            files.extend(options.audio.as_deref());
            files.extend(options.cover.as_deref());
            files.extend(options.metadata.as_deref());
            self.report(&cx.download.id, &ended.tail, &files).await;
        }
        verdict
    }

    /// A cover that is not there is left out: the video is complete without it, and the log says so.
    async fn without_missing_cover(&self, download: &str, options: &mut MuxOptions) {
        let Some(cover) = &options.cover else {
            return;
        };
        if !tokio::fs::try_exists(cover).await.unwrap_or(false) {
            options.cover = None;
            self.log
                .write(download, Failure::new("media.no_cover"))
                .await;
        }
    }
}

#[async_trait]
impl Step for Mux {
    fn id(&self) -> &str {
        "mux"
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
        let mut options = MuxOptions::deserialize(options).map_err(|_| not_started("options"))?;
        let Some(part) = options.video.clone().or_else(|| options.audio.clone()) else {
            return Ok(files);
        };
        require_full_paths(&options)?;
        let program = self.ffmpeg(&cx.stop).await?;
        self.without_missing_cover(&cx.download.id, &mut options)
            .await;
        let choice = choose(&options);
        let out = name::reserve(&part, choice.format.extension()).await?;
        self.tell(&cx.download.id, &choice).await;
        self.join(&program, &options, &out, &mut cx).await?;
        Ok(replace_parts(files, &options, out))
    }
}

/// ffmpeg reads a name that starts with a dash as an option, so every part, cover and metadata file has a full path.
fn require_full_paths(options: &MuxOptions) -> Result<(), StepError> {
    let parts = [
        options.video.as_deref(),
        options.audio.as_deref(),
        options.cover.as_deref(),
        options.metadata.as_deref(),
    ];
    if parts.into_iter().flatten().all(Path::is_absolute) {
        Ok(())
    } else {
        Err(not_started("relative"))
    }
}

/// The result takes the place of the first part in the list; the other files stay where they are.
fn replace_parts(files: Vec<PathBuf>, options: &MuxOptions, out: PathBuf) -> Vec<PathBuf> {
    let parts = [options.video.as_ref(), options.audio.as_ref()];
    let mut result = Vec::with_capacity(files.len());
    let mut out = Some(out);
    for file in files {
        if parts.contains(&Some(&file)) {
            result.extend(out.take());
        } else {
            result.push(file);
        }
    }
    result.extend(out);
    result
}

fn judge(how: &How, limit: Duration) -> Result<(), StepError> {
    match how {
        How::Exited(0) => Ok(()),
        How::Exited(code) => Err(failed(*code)),
        How::Unstarted => Err(failed(-1)),
        How::TimedOut => Err(timed_out(limit)),
        How::Stopped => Err(stopped()),
    }
}

fn error(failure: Failure, retryable: bool) -> StepError {
    StepError { failure, retryable }
}

fn tool_off() -> StepError {
    error(Failure::new("tool.off").with("name", FFMPEG), false)
}

fn not_started(reason: &str) -> StepError {
    error(
        Failure::new("mux.not_started").with("reason", reason),
        false,
    )
}

fn failed(exit: i32) -> StepError {
    error(Failure::new("mux.failed").with("exit", exit), false)
}

fn timed_out(limit: Duration) -> StepError {
    error(
        Failure::new("mux.timeout").with("seconds", limit.as_secs()),
        false,
    )
}

fn stopped() -> StepError {
    error(Failure::new("mux.stopped"), true)
}

fn container_changed(codec: &str) -> Failure {
    Failure::new("mux.container_changed")
        .with("from", "mp4")
        .with("to", "mkv")
        .with("codec", codec)
}
