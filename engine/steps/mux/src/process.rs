//! Starting ffmpeg: directly with a list of arguments, never through a shell, with a limit of
//! time and until the engine asks to stop. What ffmpeg says on stderr is read all the time, so
//! it never waits for a reader.
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStderr, Command};
use xd_core::control::Stop;

/// How many of the last lines of ffmpeg are kept for the log.
const TAIL: usize = 20;

/// How ffmpeg ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum How {
    /// The program could not be started.
    Unstarted,
    /// By itself, with this code; `-1` when there is none (a signal ended it).
    Exited(i32),
    /// The limit of time passed and ffmpeg was ended.
    TimedOut,
    /// The engine asked to stop and ffmpeg was ended.
    Stopped,
}

/// What came of one start.
#[derive(Debug)]
pub(crate) struct Ended {
    pub(crate) how: How,
    /// The last lines of stderr, oldest first, without empty lines or line endings.
    pub(crate) tail: Vec<String>,
}

/// Ends the program and waits until it is gone, so its files are free.
async fn kill(child: &mut Child, how: How) -> How {
    let _ = child.kill().await;
    how
}

async fn end(child: &mut Child, limit: Duration, stop: &mut Stop) -> How {
    tokio::select! {
        status = child.wait() => {
            How::Exited(status.ok().and_then(|status| status.code()).unwrap_or(-1))
        }
        () = tokio::time::sleep(limit) => kill(child, How::TimedOut).await,
        () = stop.wait() => kill(child, How::Stopped).await,
    }
}

fn keep(tail: &mut VecDeque<String>, raw: &[u8]) {
    let text = String::from_utf8_lossy(raw);
    let line = text.trim_end_matches(['\r', '\n']);
    if line.trim().is_empty() {
        return;
    }
    if tail.len() == TAIL {
        tail.pop_front();
    }
    tail.push_back(line.to_owned());
}

/// Reads to the end of the stream and returns the last lines. Bytes that are no text are replaced.
async fn read_tail(stream: ChildStderr) -> Vec<String> {
    let mut reader = BufReader::new(stream);
    let mut tail = VecDeque::with_capacity(TAIL);
    let mut raw = Vec::new();
    while reader
        .read_until(b'\n', &mut raw)
        .await
        .is_ok_and(|read| read > 0)
    {
        keep(&mut tail, &raw);
        raw.clear();
    }
    tail.into()
}

/// Starts the program and waits for its end, the limit or the stop.
pub(crate) async fn run(
    program: &Path,
    args: &[OsString],
    limit: Duration,
    stop: &mut Stop,
) -> Ended {
    let spawned = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let Ok(mut child) = spawned else {
        return Ended {
            how: How::Unstarted,
            tail: Vec::new(),
        };
    };
    let stream = child.stderr.take().expect("stderr is piped");
    let (how, tail) = tokio::join!(end(&mut child, limit, stop), read_tail(stream));
    Ended { how, tail }
}
