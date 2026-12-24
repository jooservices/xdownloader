//! The step with a fake ffmpeg: the arguments are the real ones, the program is `xd-fake-ffmpeg`.
//!
//! What the fake does is written in the parts themselves, one directive per line, see
//! `tests/support/fake_ffmpeg.rs`. A part without a directive is a good part.
use async_trait::async_trait;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use xd_core::control::{Failure, Secret, SecretError, Secrets, Snapshot, State, Stop};
use xd_core::lane::{Lane, Lanes};
use xd_core::step::{Step, StepContext, StepError};
use xd_step_mux::{Codecs, Container, DownloadLog, LONGEST, Mux, MuxOptions, Tools, arguments};

const FAKE: &str = env!("CARGO_BIN_EXE_xd-fake-ffmpeg");
const DOWNLOAD: &str = "dl_00000000000000000000000001";

/// ffmpeg of the user: it is found only after the user has agreed to it.
struct Programs {
    agreed: AtomicBool,
    path: PathBuf,
    asked: Mutex<Vec<String>>,
}
impl Programs {
    fn new(agreed: bool, path: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            agreed: AtomicBool::new(agreed),
            path: path.into(),
            asked: Mutex::default(),
        })
    }
    /// What `PUT /tools/ffmpeg { accepted: true }` does.
    fn agree(&self) {
        self.agreed.store(true, Ordering::SeqCst);
    }
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}
#[async_trait]
impl Tools for Programs {
    async fn program(&self, name: &str, _stop: Stop) -> Result<Option<PathBuf>, StepError> {
        self.asked.lock().unwrap().push(name.to_owned());
        Ok(self
            .agreed
            .load(Ordering::SeqCst)
            .then(|| self.path.clone()))
    }
}

/// A program that is agreed to but cannot be loaded.
struct Unloadable;
#[async_trait]
impl Tools for Unloadable {
    async fn program(&self, _name: &str, _stop: Stop) -> Result<Option<PathBuf>, StepError> {
        Err(StepError {
            failure: Failure::new("tool.checksum"),
            retryable: false,
        })
    }
}

/// The log of the download.
#[derive(Default)]
struct Journal(Mutex<Vec<(String, Failure)>>);
impl Journal {
    fn entries(&self, code: &str) -> Vec<Failure> {
        let all = self.0.lock().unwrap();
        all.iter()
            .filter(|(_, entry)| entry.code == code)
            .map(|(_, entry)| entry.clone())
            .collect()
    }
    /// The lines of ffmpeg, in the order they were written.
    fn lines(&self) -> Vec<String> {
        self.entries("mux.output")
            .iter()
            .map(|entry| entry.values["line"].clone())
            .collect()
    }
    fn downloads(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .map(|(id, _)| id.clone())
            .collect()
    }
}
#[async_trait]
impl DownloadLog for Journal {
    async fn write(&self, download: &str, entry: Failure) {
        self.0.lock().unwrap().push((download.to_owned(), entry));
    }
}

/// The step asks for no password and no lane.
struct Vault;
#[async_trait]
impl Secrets for Vault {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        unreachable!("mux asks for no secret")
    }
    async fn put(&self, _: &str, _: Secret) -> Result<String, SecretError> {
        unreachable!("mux stores no secret")
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        unreachable!("mux removes no secret")
    }
}
struct Roads;
#[async_trait]
impl Lanes for Roads {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        unreachable!("mux opens no connection")
    }
    async fn changed(&self) {
        unreachable!("mux opens no connection")
    }
}

fn snapshot() -> Snapshot {
    Snapshot {
        revision: 1,
        added_at: 0,
        failure: None,
        plan: Default::default(),
        group: None,
        by: "user".into(),
        owner: "local".into(),
        size: None,
        done: 0,
        paused_by: None,
        hold: None,
        state: State::Completed,
        desired: Default::default(),
        request: Default::default(),
        target: Default::default(),
        name: "clip".into(),
        id: DOWNLOAD.into(),
    }
}

/// A folder with the parts, a step and what it needs.
struct Rig {
    dir: tempfile::TempDir,
    programs: Arc<Programs>,
    journal: Arc<Journal>,
    quiet: watch::Sender<bool>,
    stop: Stop,
}
impl Rig {
    fn new(agreed: bool) -> Self {
        let (quiet, rx) = watch::channel(false);
        Self {
            dir: tempfile::tempdir().unwrap(),
            programs: Programs::new(agreed, FAKE),
            journal: Arc::default(),
            quiet,
            stop: Stop(rx),
        }
    }
    fn mux(&self) -> Mux {
        Mux::new(self.programs.clone(), self.journal.clone())
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    /// A part; what is in it tells the fake what to do.
    fn part(&self, name: &str, directives: &[&str]) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, directives.join("\n")).unwrap();
        path
    }
    async fn run(
        &self,
        mux: &Mux,
        files: &[PathBuf],
        options: Value,
    ) -> Result<Vec<PathBuf>, StepError> {
        let download = snapshot();
        let cx = StepContext {
            download: &download,
            secrets: &Vault,
            lanes: &Roads,
            stop: self.stop.clone(),
        };
        mux.run(files.to_vec(), &options, cx).await
    }
    /// The arguments of every call of the fake, oldest first.
    fn calls(&self) -> Vec<Vec<String>> {
        let text = fs::read_to_string(self.path("xd-fake-ffmpeg.calls")).unwrap_or_default();
        text.lines()
            .map(|line| line.split('\u{1f}').map(str::to_owned).collect())
            .collect()
    }
}

/// Two parts, H.264 and AAC, for the container `to`.
fn join(video: &Path, audio: &Path, to: &str) -> Value {
    json!({
        "video": video,
        "audio": audio,
        "to": to,
        "codecs": { "video": "h264", "audio": "aac" },
    })
}

fn failure(error: &StepError) -> (&str, bool) {
    (error.failure.code.as_str(), error.retryable)
}

fn value<'a>(error: &'a StepError, key: &str) -> &'a str {
    error.failure.values[key].as_str()
}

fn lines(count: std::ops::RangeInclusive<u32>) -> Vec<String> {
    count.map(|n| format!("ffmpeg line {n}")).collect()
}

fn size(path: &Path) -> u64 {
    fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

// ---- AC1: formats that fit are joined without encoding ----

#[tokio::test]
async fn h264_and_aac_are_joined_into_mp4_without_encoding_ac1() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    let options = join(&video, &audio, "mp4");

    let files = rig
        .run(&rig.mux(), &[video.clone(), audio.clone()], options)
        .await
        .unwrap();

    assert_eq!(files, vec![rig.path("clip.mp4")]);
    assert_eq!(fs::read_to_string(&files[0]).unwrap(), "output as mp4\n");
    let calls = rig.calls();
    assert_eq!(calls.len(), 1);
    let chosen = MuxOptions {
        video: Some(video),
        audio: Some(audio),
        to: Container::Mp4,
        codecs: Codecs {
            video: Some("h264".into()),
            audio: Some("aac".into()),
        },
        cover: None,
        metadata: None,
        cut: None,
        remove: Vec::new(),
    };
    let sent: Vec<String> = arguments(&chosen, &files[0])
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert_eq!(calls[0], sent);
    assert!(calls[0].windows(2).any(|pair| pair == ["-c", "copy"]));
    assert!(!calls[0].iter().any(|arg| arg.starts_with("lib")));
}

#[tokio::test]
async fn a_good_run_keeps_the_parts_where_they_are_ac1() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &["say hello"]);
    let audio = rig.part("clip.audio", &[]);
    let options = join(&video, &audio, "mp4");

    rig.run(&rig.mux(), &[video.clone(), audio.clone()], options)
        .await
        .unwrap();

    assert!(video.exists() && audio.exists());
    assert!(
        rig.journal.lines().is_empty(),
        "a good run writes nothing to the log"
    );
}

#[tokio::test]
async fn the_log_is_the_log_of_this_download() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &["lines 3", "exit 1"]);
    let options = join(&video, &audio, "mp4");

    rig.run(&rig.mux(), &[video, audio], options)
        .await
        .unwrap_err();

    assert_eq!(rig.journal.downloads(), vec![DOWNLOAD; 3]);
}

#[tokio::test]
async fn sound_only_makes_an_mp3() {
    let rig = Rig::new(true);
    let audio = rig.part("song.audio", &[]);
    let options = json!({ "audio": audio, "to": "mp4", "codecs": { "audio": "opus" } });

    let files = rig
        .run(&rig.mux(), slice::from_ref(&audio), options)
        .await
        .unwrap();

    assert_eq!(files, vec![rig.path("song.mp3")]);
    assert_eq!(fs::read_to_string(&files[0]).unwrap(), "output as mp3\n");
    let call = &rig.calls()[0];
    assert!(call.windows(2).any(|pair| pair == ["-c:a", "libmp3lame"]));
    assert!(call.windows(2).any(|pair| pair == ["-b:a", "192k"]));
}

#[tokio::test]
async fn a_video_with_its_own_sound_is_converted_as_a_copy() {
    let rig = Rig::new(true);
    let video = rig.part("movie.webm", &[]);
    let options =
        json!({ "video": video, "to": "mkv", "codecs": { "video": "vp9", "audio": "opus" } });

    let files = rig
        .run(&rig.mux(), slice::from_ref(&video), options)
        .await
        .unwrap();

    assert_eq!(files, vec![rig.path("movie.mkv")]);
    assert_eq!(
        fs::read_to_string(&files[0]).unwrap(),
        "output as matroska\n"
    );
    assert!(video.exists());
}

// ---- Vorbis needs MKV: MKV is taken and the user is told ----

#[tokio::test]
async fn vorbis_takes_mkv_when_mp4_was_chosen_and_the_user_is_told() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    let options = json!({
        "video": video,
        "audio": audio,
        "to": "mp4",
        "codecs": { "video": "vp9", "audio": "vorbis" },
    });

    let files = rig.run(&rig.mux(), &[video, audio], options).await.unwrap();

    assert_eq!(files, vec![rig.path("clip.mkv")]);
    assert_eq!(
        fs::read_to_string(&files[0]).unwrap(),
        "output as matroska\n"
    );
    let told = Failure::new("mux.container_changed")
        .with("from", "mp4")
        .with("to", "mkv")
        .with("codec", "vorbis");
    assert_eq!(rig.journal.entries("mux.container_changed"), vec![told]);
}

#[tokio::test]
async fn mkv_chosen_by_the_user_needs_no_word() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    let options = json!({
        "video": video,
        "audio": audio,
        "to": "mkv",
        "codecs": { "video": "vp9", "audio": "vorbis" },
    });

    let files = rig.run(&rig.mux(), &[video, audio], options).await.unwrap();

    assert_eq!(files, vec![rig.path("clip.mkv")]);
    assert!(rig.journal.downloads().is_empty());
}

#[tokio::test]
async fn mp4_that_fits_needs_no_word() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);

    rig.run(
        &rig.mux(),
        &[video.clone(), audio.clone()],
        join(&video, &audio, "mp4"),
    )
    .await
    .unwrap();

    assert!(rig.journal.downloads().is_empty());
}

// ---- AC2: ffmpeg was not agreed to ----

#[tokio::test]
async fn ffmpeg_that_is_not_agreed_keeps_the_parts_and_works_after_the_user_agrees_ac2() {
    let rig = Rig::new(false);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    let files = [video.clone(), audio.clone()];
    let mux = rig.mux();

    let error = rig
        .run(&mux, &files, join(&video, &audio, "mp4"))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("tool.off", false));
    assert_eq!(value(&error, "name"), "ffmpeg");
    assert_eq!(error.failure.values.len(), 1);
    assert!(video.exists() && audio.exists());
    assert!(rig.calls().is_empty(), "nothing was started");
    assert!(!rig.path("clip.mp4").exists());

    // PUT /tools/ffmpeg { accepted: true }
    rig.programs.agree();
    let done = rig
        .run(&mux, &files, join(&video, &audio, "mp4"))
        .await
        .unwrap();

    assert_eq!(done, vec![rig.path("clip.mp4")]);
    assert!(done[0].exists());
    assert_eq!(rig.programs.asked(), vec!["ffmpeg", "ffmpeg"]);
}

#[tokio::test]
async fn a_tool_that_cannot_be_loaded_ends_the_step_with_its_own_failure_ac2() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    let mux = Mux::new(Arc::new(Unloadable), rig.journal.clone());

    let error = rig
        .run(
            &mux,
            &[video.clone(), audio.clone()],
            join(&video, &audio, "mp4"),
        )
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("tool.checksum", false));
    assert!(video.exists() && audio.exists());
    assert!(rig.calls().is_empty());
}

#[tokio::test]
async fn nothing_to_join_asks_for_no_tool_and_returns_the_files() {
    let rig = Rig::new(false);
    let other = rig.part("notes.txt", &[]);

    let files = rig
        .run(&rig.mux(), slice::from_ref(&other), json!({ "to": "mp4" }))
        .await
        .unwrap();

    assert_eq!(files, vec![other]);
    assert!(rig.programs.asked().is_empty());
}

// ---- AC3: ffmpeg ends with an error ----

#[tokio::test]
async fn a_damaged_sound_file_keeps_both_parts_and_logs_the_last_20_lines_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &["lines 30", "exit 1"]);
    let options = join(&video, &audio, "mp4");

    let error = rig
        .run(&rig.mux(), &[video.clone(), audio.clone()], options)
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("mux.failed", false));
    assert_eq!(value(&error, "exit"), "1");
    assert_eq!(error.failure.values.len(), 1);
    assert!(video.exists() && audio.exists());
    assert_eq!(rig.journal.lines(), lines(11..=30));
}

#[tokio::test]
async fn the_unfinished_output_is_removed_when_ffmpeg_fails_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &["partial", "exit 2"]);
    let options = join(&video, &audio, "mp4");

    let error = rig
        .run(&rig.mux(), &[video, audio], options)
        .await
        .unwrap_err();

    assert_eq!(value(&error, "exit"), "2");
    assert!(!rig.path("clip.mp4").exists());
}

#[tokio::test]
async fn fewer_than_20_lines_are_all_in_the_log_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &["say first", "say   second", "exit 1"]);
    let options = join(&video, &audio, "mkv");

    rig.run(&rig.mux(), &[video, audio], options)
        .await
        .unwrap_err();

    assert_eq!(rig.journal.lines(), vec!["first", "  second"]);
}

#[tokio::test]
async fn the_line_ending_of_the_system_and_empty_lines_are_not_in_the_log_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part(
        "clip.audio",
        &[
            "crlf first",
            "say",
            "say   ",
            "crlf",
            "say second",
            "exit 1",
        ],
    );

    rig.run(
        &rig.mux(),
        &[video.clone(), audio.clone()],
        join(&video, &audio, "mp4"),
    )
    .await
    .unwrap_err();

    assert_eq!(rig.journal.lines(), vec!["first", "second"]);
}

#[tokio::test]
async fn exactly_20_lines_are_all_in_the_log_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &["lines 20", "exit 1"]);

    rig.run(
        &rig.mux(),
        &[video.clone(), audio.clone()],
        join(&video, &audio, "mp4"),
    )
    .await
    .unwrap_err();

    assert_eq!(rig.journal.lines(), lines(1..=20));
}

#[tokio::test]
async fn ffmpeg_that_says_nothing_leaves_an_empty_log_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &["exit 9"]);

    let error = rig
        .run(
            &rig.mux(),
            &[video.clone(), audio.clone()],
            join(&video, &audio, "mp4"),
        )
        .await
        .unwrap_err();

    assert_eq!(value(&error, "exit"), "9");
    assert!(rig.journal.downloads().is_empty());
}

#[tokio::test]
async fn private_data_of_ffmpeg_never_reaches_the_log_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("secret-holiday.video", &[]);
    let audio = rig.part("secret-song.audio", &["leak", "exit 2"]);
    let options = join(&video, &audio, "mp4");

    rig.run(&rig.mux(), &[video, audio], options)
        .await
        .unwrap_err();

    let lines = rig.journal.lines();
    let all = lines.join("\n");
    for secret in [
        "secret-holiday",
        "secret-song",
        "SECRET",
        "token",
        "private/path",
        "session",
    ] {
        assert!(!all.contains(secret), "{secret} is in the log: {all}");
    }
    let folder = rig.dir.path().to_string_lossy().into_owned();
    assert!(!all.contains(&folder), "a path is in the log: {all}");
    assert!(
        lines.contains(&"Input #0, from '….video':".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"Input #0, from '….audio':".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"….audio: Invalid data found when processing input".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"Output #0, to '….mp4':".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"Opening 'https://cdn.example.com/….mp4' for reading".to_owned()),
        "{lines:?}"
    );
    assert!(lines.contains(&"Cookie: …".to_owned()), "{lines:?}");
}

#[tokio::test]
async fn an_end_without_a_code_is_exit_minus_one_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &["abort"]);

    let error = rig
        .run(
            &rig.mux(),
            &[video.clone(), audio.clone()],
            join(&video, &audio, "mp4"),
        )
        .await
        .unwrap_err();

    assert_eq!(error.failure.code, "mux.failed");
    let exit: i64 = value(&error, "exit").parse().unwrap();
    assert_ne!(exit, 0);
    if cfg!(unix) {
        assert_eq!(exit, -1, "a signal has no code");
    }
    assert!(video.exists() && audio.exists());
}

#[tokio::test]
async fn a_program_that_cannot_start_is_exit_minus_one_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    let missing = Programs::new(true, rig.path("no-such-ffmpeg"));
    let mux = Mux::new(missing, rig.journal.clone());

    let error = rig
        .run(
            &mux,
            &[video.clone(), audio.clone()],
            join(&video, &audio, "mp4"),
        )
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("mux.failed", false));
    assert_eq!(value(&error, "exit"), "-1");
    assert!(video.exists() && audio.exists());
    assert!(
        !rig.path("clip.mp4").exists(),
        "the reserved file is removed"
    );
    assert!(rig.journal.downloads().is_empty());
}

#[tokio::test]
async fn a_lot_of_output_does_not_block_ffmpeg_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &["lines 20000", "exit 1"]);

    let error = rig
        .run(
            &rig.mux(),
            &[video.clone(), audio.clone()],
            join(&video, &audio, "mp4"),
        )
        .await
        .unwrap_err();

    assert_eq!(value(&error, "exit"), "1");
    assert_eq!(rig.journal.lines(), lines(19981..=20000));
}

#[tokio::test]
async fn bytes_that_are_no_text_and_a_last_line_without_an_ending_are_in_the_log_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &["raw", "bare the last one", "exit 1"]);

    rig.run(
        &rig.mux(),
        &[video.clone(), audio.clone()],
        join(&video, &audio, "mp4"),
    )
    .await
    .unwrap_err();

    assert_eq!(
        rig.journal.lines(),
        vec!["bad \u{fffd}\u{fffd} bytes", "the last one"]
    );
}

#[tokio::test]
async fn names_without_an_ending_are_hidden_too_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("clipvideo", &[]);
    let audio = rig.part("clipaudio", &["leak", "exit 2"]);

    rig.run(
        &rig.mux(),
        &[video.clone(), audio.clone()],
        join(&video, &audio, "mp4"),
    )
    .await
    .unwrap_err();

    let lines = rig.journal.lines();
    assert!(
        lines.contains(&"Input #0, from '…':".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"…: Invalid data found when processing input".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"Output #0, to '….mp4':".to_owned()),
        "{lines:?}"
    );
    assert!(!lines.join("\n").contains("clip"), "{lines:?}");
}

#[tokio::test]
async fn vorbis_with_ffmpeg_not_agreed_says_nothing_about_mkv() {
    let rig = Rig::new(false);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    let options = json!({
        "video": video,
        "audio": audio,
        "to": "mp4",
        "codecs": { "audio": "vorbis" },
    });

    let error = rig
        .run(&rig.mux(), &[video, audio], options)
        .await
        .unwrap_err();

    assert_eq!(error.failure.code, "tool.off");
    assert!(rig.journal.downloads().is_empty());
}

#[tokio::test]
async fn when_no_name_is_free_nothing_is_started() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    fs::write(rig.path("clip.mp4"), "taken").unwrap();
    for number in 2..=1000 {
        fs::write(rig.path(&format!("clip ({number}).mp4")), "taken").unwrap();
    }

    let error = rig
        .run(
            &rig.mux(),
            &[video.clone(), audio.clone()],
            join(&video, &audio, "mp4"),
        )
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("file.no_free_name", false));
    assert!(video.exists() && audio.exists());
    assert!(rig.calls().is_empty());
    assert_eq!(
        fs::read_to_string(rig.path("clip (1000).mp4")).unwrap(),
        "taken"
    );
}

#[tokio::test]
async fn a_part_that_is_gone_makes_ffmpeg_fail_and_nothing_is_left_ac3() {
    let rig = Rig::new(true);
    let video = rig.path("gone.video");
    let audio = rig.part("clip.audio", &[]);

    let error = rig
        .run(
            &rig.mux(),
            &[video.clone(), audio.clone()],
            join(&video, &audio, "mp4"),
        )
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("mux.failed", false));
    assert_eq!(value(&error, "exit"), "1");
    assert_eq!(
        rig.journal.lines(),
        vec!["….video: No such file or directory"]
    );
    assert!(audio.exists());
    assert!(!rig.path("gone.mp4").exists());
}

#[tokio::test]
async fn a_folder_that_is_gone_is_a_disk_failure_and_nothing_is_started() {
    let rig = Rig::new(true);
    let video = rig.path("gone").join("clip.video");
    let audio = rig.path("gone").join("clip.audio");

    let error = rig
        .run(
            &rig.mux(),
            &[video.clone(), audio.clone()],
            join(&video, &audio, "mp4"),
        )
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("disk.failed", false));
    assert!(rig.calls().is_empty());
}

#[tokio::test]
async fn two_results_with_one_name_in_one_folder_get_two_names() {
    let rig = Rig::new(true);
    let first = (rig.part("clip.video", &[]), rig.part("clip.audio", &[]));
    let second = (rig.part("clip.video2", &[]), rig.part("clip.audio2", &[]));
    let (one, two) = (rig.mux(), rig.mux());
    let one_files = [first.0.clone(), first.1.clone()];
    let two_files = [second.0.clone(), second.1.clone()];

    let (done_one, done_two) = tokio::join!(
        rig.run(&one, &one_files, join(&first.0, &first.1, "mp4")),
        rig.run(&two, &two_files, join(&second.0, &second.1, "mp4")),
    );

    let (done_one, done_two) = (done_one.unwrap(), done_two.unwrap());
    assert_ne!(done_one, done_two);
    assert!(done_one[0].exists() && done_two[0].exists());
    let mut names = vec![done_one[0].clone(), done_two[0].clone()];
    names.sort();
    assert_eq!(names, vec![rig.path("clip (2).mp4"), rig.path("clip.mp4")]);
}

#[test]
fn ffmpeg_may_take_two_hours() {
    assert_eq!(LONGEST, Duration::from_secs(2 * 60 * 60));
}

// ---- A limit of time, and a stop ----

#[tokio::test]
async fn ffmpeg_that_takes_too_long_is_ended_and_the_parts_are_kept() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &["say stuck", "hang"]);
    let mux = rig.mux().with_limit(Duration::from_secs(3));

    let error = rig
        .run(
            &mux,
            &[video.clone(), audio.clone()],
            join(&video, &audio, "mp4"),
        )
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("mux.timeout", false));
    assert_eq!(value(&error, "seconds"), "3");
    assert!(video.exists() && audio.exists());
    assert!(!rig.path("clip.mp4").exists());
    assert_eq!(rig.journal.lines(), vec!["stuck"]);
    assert_ended(&rig.path("clip.mp4.beat")).await;
}

#[tokio::test]
async fn a_stop_ends_ffmpeg_and_the_step_may_be_tried_again() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &["hang"]);
    let options = join(&video, &audio, "mp4");
    let files = [video.clone(), audio.clone()];
    let mux = rig.mux();
    let ending = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        rig.quiet.send(true).unwrap();
    };

    let (done, ()) = tokio::join!(rig.run(&mux, &files, options), ending);

    let error = done.unwrap_err();
    assert_eq!(failure(&error), ("mux.stopped", true));
    assert!(video.exists() && audio.exists());
    assert!(!rig.path("clip.mp4").exists());
    assert_ended(&rig.path("clip.mp4.beat")).await;
}

/// The fake writes a byte to the file while it lives: when the file stops growing, it is gone.
async fn assert_ended(beat: &Path) {
    let before = size(beat);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(size(beat), before, "ffmpeg still runs");
}

// ---- Where the result goes, and what is returned ----

#[tokio::test]
async fn a_name_that_is_taken_gets_a_number() {
    let rig = Rig::new(true);
    let video = rig.part("clip.mp4", &[]);
    let audio = rig.part("clip.m4a", &[]);
    fs::write(rig.path("clip (2).mp4"), "taken").unwrap();

    let files = rig
        .run(
            &rig.mux(),
            &[video.clone(), audio.clone()],
            join(&video, &audio, "mp4"),
        )
        .await
        .unwrap();

    assert_eq!(files, vec![rig.path("clip (3).mp4")]);
    assert_eq!(
        fs::read_to_string(rig.path("clip (2).mp4")).unwrap(),
        "taken"
    );
    assert!(video.exists() && audio.exists());
}

#[tokio::test]
async fn the_result_takes_the_place_of_the_parts_and_other_files_stay() {
    let rig = Rig::new(true);
    let before = rig.part("cover.jpg", &[]);
    let video = rig.part("clip.video", &[]);
    let after = rig.part("notes.txt", &[]);
    let audio = rig.part("clip.audio", &[]);
    let files = [before.clone(), video.clone(), after.clone(), audio.clone()];

    let done = rig
        .run(&rig.mux(), &files, join(&video, &audio, "mp4"))
        .await
        .unwrap();

    assert_eq!(done, vec![before, rig.path("clip.mp4"), after]);
}

#[tokio::test]
async fn a_result_of_parts_that_are_not_in_the_list_is_added_to_it() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    let other = rig.part("notes.txt", &[]);

    let done = rig
        .run(
            &rig.mux(),
            slice::from_ref(&other),
            join(&video, &audio, "mkv"),
        )
        .await
        .unwrap();

    assert_eq!(done, vec![other, rig.path("clip.mkv")]);
}

#[tokio::test]
async fn the_result_is_next_to_the_part_with_the_picture() {
    let rig = Rig::new(true);
    fs::create_dir(rig.path("sound")).unwrap();
    let audio = rig.path("sound").join("clip.audio");
    fs::write(&audio, "").unwrap();
    let video = rig.part("clip.video", &[]);

    let done = rig
        .run(
            &rig.mux(),
            &[video.clone(), audio.clone()],
            join(&video, &audio, "mp4"),
        )
        .await
        .unwrap();

    assert_eq!(done, vec![rig.path("clip.mp4")]);
}

// ---- Options ----

#[tokio::test]
async fn cut_is_filled_by_another_ticket_and_changes_nothing_yet() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    let mut options = join(&video, &audio, "mp4");
    options["cut"] = json!({ "start": 1.5, "end": 9.0 });

    let done = rig
        .run(&rig.mux(), &[video.clone(), audio.clone()], options)
        .await
        .unwrap();

    assert_eq!(done, vec![rig.path("clip.mp4")]);
    let plain = join(&video, &audio, "mp4");
    let second = rig.run(&rig.mux(), &[video, audio], plain).await.unwrap();
    assert_eq!(second, vec![rig.path("clip (2).mp4")]);
    let calls = rig.calls();
    assert_eq!(
        calls[0][..calls[0].len() - 1],
        calls[1][..calls[1].len() - 1]
    );
}

#[tokio::test]
async fn options_that_do_not_fit_are_refused_before_anything_starts() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let bad = [
        Value::Null,
        json!("mp4"),
        json!({}),
        json!({ "to": "avi", "video": video }),
        json!({ "to": "mp4", "video": 7 }),
        json!({ "to": "mp4", "video": video, "colour": "red" }),
        json!({ "to": "mp4", "video": video, "codecs": { "video": 1 } }),
        json!({ "to": "mp4", "video": video, "codecs": { "subtitles": "webvtt" } }),
        json!({ "to": "mp4", "video": video, "cut": { "start": "a", "end": 2 } }),
    ];
    for options in bad {
        let error = rig
            .run(&rig.mux(), slice::from_ref(&video), options.clone())
            .await
            .unwrap_err();

        assert_eq!(failure(&error), ("mux.not_started", false), "{options}");
        assert_eq!(value(&error, "reason"), "options", "{options}");
    }
    assert!(rig.programs.asked().is_empty());
    assert!(rig.calls().is_empty());
}

#[tokio::test]
async fn cover_and_metadata_without_a_full_path_are_refused() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    for key in ["cover", "metadata"] {
        let mut options = json!({ "video": video, "to": "mp4" });
        options[key] = json!("-meta.txt");

        let error = rig
            .run(&rig.mux(), slice::from_ref(&video), options)
            .await
            .unwrap_err();

        assert_eq!(failure(&error), ("mux.not_started", false), "{key}");
        assert_eq!(value(&error, "reason"), "relative", "{key}");
    }
    assert!(rig.calls().is_empty());
}

#[tokio::test]
async fn parts_without_a_full_path_are_refused() {
    let rig = Rig::new(true);
    let good = rig.part("clip.audio", &[]);
    for (video, audio) in [
        (json!("-clip.video"), json!(good)),
        (json!(rig.path("clip.video")), json!("-clip.audio")),
        (json!("clip.video"), Value::Null),
        (Value::Null, json!("clip.audio")),
    ] {
        let options = json!({ "video": video, "audio": audio, "to": "mp4" });

        let error = rig
            .run(&rig.mux(), slice::from_ref(&good), options)
            .await
            .unwrap_err();

        assert_eq!(
            failure(&error),
            ("mux.not_started", false),
            "{video} {audio}"
        );
        assert_eq!(value(&error, "reason"), "relative", "{video} {audio}");
    }
    assert!(rig.programs.asked().is_empty());
}

#[test]
fn the_id_and_the_schema_of_the_options_are_stable() {
    let rig = Rig::new(true);
    let mux = rig.mux();

    assert_eq!(mux.id(), "mux");
    let schema: Value = serde_json::from_str(mux.options_schema()).unwrap();
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["required"], json!(["to"]));
    assert_eq!(schema["additionalProperties"], json!(false));
    for key in [
        "video", "audio", "to", "codecs", "cover", "metadata", "cut", "remove",
    ] {
        assert!(schema["properties"][key].is_object(), "{key}");
    }
    assert_eq!(schema["properties"]["to"]["enum"], json!(["mp4", "mkv"]));
}

// ---- XDWL-345: cover, metadata, chapters, parts left out ----

fn with(mut options: Value, key: &str, value: Value) -> Value {
    options[key] = value;
    options
}

fn seen(rig: &Rig, name: &str) -> String {
    fs::read_to_string(rig.path(&format!("{name}.seen"))).unwrap()
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[tokio::test]
async fn the_metadata_file_and_the_cover_are_inputs_of_ffmpeg_ac1() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    let meta = rig.part("meta.txt", &[]);
    let cover = rig.part("cover.jpg", &[]);
    let options = with(join(&video, &audio, "mp4"), "metadata", json!(meta));
    let options = with(options, "cover", json!(cover));

    let done = rig
        .run(&rig.mux(), &[video.clone(), audio.clone()], options)
        .await
        .unwrap();

    assert_eq!(done, vec![rig.path("clip.mp4")]);
    let call = &rig.calls()[0];
    let has = |path: &Path| call.contains(&path.to_string_lossy().into_owned());
    assert!(has(&meta) && has(&cover));
    assert!(call.contains(&"-map_chapters".to_owned()));
    assert!(rig.journal.entries("media.no_cover").is_empty());
}

#[tokio::test]
async fn a_cover_that_answers_404_leaves_a_complete_video_and_a_log_entry_ac3() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    let options = with(
        join(&video, &audio, "mp4"),
        "cover",
        json!(rig.path("cover.jpg")),
    );

    let done = rig
        .run(&rig.mux(), &[video.clone(), audio.clone()], options)
        .await
        .unwrap();

    assert_eq!(done, vec![rig.path("clip.mp4")]);
    assert!(size(&rig.path("clip.mp4")) > 0);
    let entries = rig.journal.entries("media.no_cover");
    assert_eq!(entries.len(), 1);
    assert_eq!(rig.journal.downloads(), vec![DOWNLOAD.to_owned()]);
    let call = &rig.calls()[0];
    assert!(!call.iter().any(|arg| arg.contains("cover")), "{call:?}");
    assert!(!call.contains(&"attached_pic".to_owned()));
}

#[tokio::test]
async fn parts_that_are_cut_out_are_not_in_the_lists_ffmpeg_reads_ac2() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    let audio = rig.part("clip.audio", &[]);
    let options = with(
        join(&video, &audio, "mp4"),
        "remove",
        json!([{ "start": 10.0, "end": 20.0 }]),
    );

    let done = rig
        .run(&rig.mux(), &[video.clone(), audio.clone()], options)
        .await
        .unwrap();

    assert_eq!(done, vec![rig.path("clip.mp4")]);
    for (kind, part) in [("video", &video), ("audio", &audio)] {
        let part = slashes(part);
        assert_eq!(
            seen(&rig, &format!("clip.mp4.{kind}.concat")),
            format!(
                "ffconcat version 1.0\nfile '{part}'\ninpoint 0\noutpoint 10\nfile '{part}'\ninpoint 20\n"
            )
        );
    }
}

#[tokio::test]
async fn a_part_cut_at_the_start_has_no_piece_before_it_and_a_quote_in_a_name_is_closed_ac2() {
    let rig = Rig::new(true);
    let video = rig.part("it's.video", &[]);
    let options = json!({
        "video": video,
        "to": "mp4",
        "remove": [{ "start": 0.0, "end": 5.5 }, { "start": 8.0, "end": 9.0 }],
    });

    rig.run(&rig.mux(), slice::from_ref(&video), options)
        .await
        .unwrap();

    let part = slashes(&video).replace('\'', "'\\''");
    assert_eq!(
        seen(&rig, "it's.mp4.video.concat"),
        format!(
            "ffconcat version 1.0\nfile '{part}'\ninpoint 5.5\noutpoint 8\nfile '{part}'\ninpoint 9\n"
        )
    );
}

#[tokio::test]
async fn the_lists_are_removed_when_the_run_has_ended_ac2() {
    let rig = Rig::new(true);
    let good = rig.part("good.video", &[]);
    let bad = rig.part("bad.video", &["exit 1"]);
    for (video, name) in [(&good, "good.mp4"), (&bad, "bad.mp4")] {
        let options =
            json!({ "video": video, "to": "mp4", "remove": [{ "start": 1.0, "end": 2.0 }] });

        let _ = rig.run(&rig.mux(), slice::from_ref(video), options).await;

        assert!(
            !rig.path(&format!("{name}.video.concat")).exists(),
            "{name}"
        );
    }
    assert!(rig.path("good.mp4").exists());
    assert!(!rig.path("bad.mp4").exists());
}

#[tokio::test]
async fn names_of_lists_and_cover_do_not_reach_the_log_ac2() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &["leak"]);
    let cover = rig.part("cover.jpg", &[]);
    let options = json!({
        "video": video, "to": "mp4", "cover": cover,
        "remove": [{ "start": 1.0, "end": 2.0 }],
    });
    // The fake prints the names of its inputs: with the list that is its own name.
    let _ = rig.run(&rig.mux(), slice::from_ref(&video), options).await;

    // A leak of the fake reads `clip.video`, but the list is the input: no list is read as a directive.
    for line in rig.journal.lines() {
        assert!(!line.contains("concat"), "{line}");
    }
}

#[tokio::test]
async fn a_list_that_cannot_be_written_is_a_disk_failure_and_nothing_is_started_ac2() {
    let rig = Rig::new(true);
    let video = rig.part("clip.video", &[]);
    fs::create_dir(rig.path("clip.mp4.video.concat")).unwrap();
    let options = json!({ "video": video, "to": "mp4", "remove": [{ "start": 1.0, "end": 2.0 }] });

    let error = rig
        .run(&rig.mux(), slice::from_ref(&video), options)
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("disk.failed", false));
    assert!(rig.calls().is_empty());
    assert!(!rig.path("clip.mp4").exists());
}
