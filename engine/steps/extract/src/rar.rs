//! RAR, unpacked by unrar, the program of others.
use crate::fault::Fault;
use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use xd_core::control::Stop;

/// Waits for the end of the program, the limit of time or the stop; the program is ended in the last two.
async fn end(child: &mut Child, limit: Duration, stop: &mut Stop) -> Result<Option<i32>, Fault> {
    let verdict = tokio::select! {
        status = child.wait() => return Ok(status.ok().and_then(|status| status.code())),
        () = tokio::time::sleep(limit) => Fault::TimedOut(limit.as_secs()),
        () = stop.wait() => Fault::Stopped,
    };
    let _ = child.kill().await;
    Err(verdict)
}

/// The meaning of the exit code of unrar: 0 is done and 1 is a warning only; 3 is a failed checksum,
/// which is damaged data or a password that was not right; 11 is a password that was not right.
fn judge(code: Option<i32>) -> Result<(), Fault> {
    match code {
        Some(0 | 1) => Ok(()),
        Some(3) => Err(Fault::Data),
        Some(11) => Err(Fault::Password),
        other => Err(Fault::Failed(other.unwrap_or(-1))),
    }
}

/// The folder as unrar wants it: with `/` at the end, also on Windows.
fn folder(dest: &Path) -> OsString {
    let mut text = dest.to_string_lossy().replace('\\', "/");
    text.push('/');
    text.into()
}

/// Starts unrar to unpack `archive` into `dest`. Without a password the call says `-p-`, so unrar never
/// waits for one; with a password it comes on the standard input, so it is never in a list of
/// processes. Existing files are not replaced.
pub(crate) async fn unpack(
    program: &Path,
    archive: &Path,
    dest: &Path,
    password: Option<&str>,
    limit: Duration,
    stop: &mut Stop,
) -> Result<(), Fault> {
    let mut command = Command::new(program);
    command.args(["x", "-y", "-o-", "-idq"]);
    if password.is_none() {
        command.arg("-p-");
    }
    command
        .arg(archive)
        .arg(folder(dest))
        .stdin(if password.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|_| Fault::Failed(-1))?;
    if let Some(password) = password {
        let mut input = child.stdin.take().expect("stdin is piped");
        let _ = input.write_all(format!("{password}\n").as_bytes()).await;
    }
    judge(end(&mut child, limit, stop).await?)
}
