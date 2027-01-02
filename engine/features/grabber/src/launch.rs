//! The arguments, the process, the profile folder and the end of the tree of the browser.
use crate::{crashed, failure};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use std::{fs, io};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr, Command};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use xd_core::source::SourceError;
use xd_platform_os::Processes;

/// The prefix of the name of the profile folder; the tests look for it in the process list.
pub(crate) const PREFIX: &str = "xd-grabber-";
/// The file that the browser writes in the profile folder: the port, then the path of the socket.
const PORT_FILE: &str = "DevToolsActivePort";
/// The longest the browser may take to start.
pub const START: Duration = Duration::from_secs(10);
/// The words of a browser that cannot use its own sandbox.
const NO_SANDBOX: [&str; 2] = ["No usable sandbox", "without --no-sandbox"];
/// How much of what the browser says when it ends is read.
const SAID: u64 = 16 * 1024;

/// The arguments of the browser, exactly these. `--no-sandbox` is never among them.
pub(crate) fn arguments(profile: &Path, proxy_port: u16) -> Vec<OsString> {
    let mut profile_argument = OsString::from("--user-data-dir=");
    profile_argument.push(profile);
    let mut arguments = vec![OsString::from("--headless=new"), profile_argument];
    arguments.extend(
        [
            "--incognito",
            "--disable-extensions",
            "--disable-default-apps",
            "--disable-sync",
            "--disable-background-networking",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-quic",
            "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        ]
        .map(OsString::from),
    );
    arguments.extend(
        [
            format!("--proxy-server=http://127.0.0.1:{proxy_port}"),
            "--proxy-bypass-list=<-loopback>".to_owned(),
            "--remote-debugging-port=0".to_owned(),
            "--remote-debugging-address=127.0.0.1".to_owned(),
            "about:blank".to_owned(),
        ]
        .map(OsString::from),
    );
    arguments
}

/// The folder of one scan. It is new for each scan and deleted when it is dropped.
pub(crate) struct Profile {
    dir: PathBuf,
}

impl Profile {
    /// Makes `xd-grabber-<random>` inside `base`.
    pub(crate) fn create(base: &Path) -> io::Result<Self> {
        let dir = base.join(format!("{PREFIX}{}", random_name()));
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        // On Windows a file of a process that just ended may stay locked for a moment.
        for _ in 0..20 {
            match fs::remove_dir_all(&self.dir) {
                Ok(()) => return,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

fn random_name() -> String {
    use std::hash::{BuildHasher, Hasher, RandomState};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let mut hash = RandomState::new().build_hasher();
    hash.write_u64(COUNT.fetch_add(1, Ordering::Relaxed));
    hash.write_u32(std::process::id());
    format!("{:016x}", hash.finish())
}

/// A browser that runs. Its tree is killed by [`Browser::end`] or when it is dropped, also when
/// the main process already ended and was reaped (on Unix its process group stays until every
/// child ends).
pub(crate) struct Browser {
    child: Child,
    pid: u32,
    socket: String,
    processes: Arc<dyn Processes>,
    drain: Option<JoinHandle<()>>,
    ended: bool,
    killed: bool,
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(drain) = &self.drain {
            drain.abort();
        }
        if !self.killed {
            // Kill the tree also when the main process already ended: its children may still live.
            let _ = self.processes.kill_tree(self.pid);
        }
    }
}

impl Browser {
    /// Starts the browser and waits until it has written the port of its socket.
    ///
    /// # Errors
    /// `crawl.browser_missing` when the program cannot run, `crawl.sandbox_unavailable` when it
    /// ends with the words of a missing sandbox, `crawl.js_crashed` when it ends or does not start
    /// within [`START`].
    pub(crate) async fn start(
        program: &Path,
        profile: &Path,
        proxy_port: u16,
        processes: Arc<dyn Processes>,
    ) -> Result<Self, SourceError> {
        let mut command = Command::new(program);
        command
            .args(arguments(profile, proxy_port))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command
            .spawn()
            .map_err(|_| failure("crawl.browser_missing"))?;
        let stderr = child.stderr.take();
        let pid = child.id().ok_or_else(crashed)?;
        let mut browser = Self {
            child,
            pid,
            socket: String::new(),
            processes,
            drain: None,
            ended: false,
            killed: false,
        };
        let mut stderr = stderr.ok_or_else(crashed)?;
        browser.socket = browser.wait_for_socket(profile, &mut stderr).await?;
        browser.drain = Some(tokio::spawn(async move {
            let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        }));
        Ok(browser)
    }

    async fn wait_for_socket(
        &mut self,
        profile: &Path,
        stderr: &mut ChildStderr,
    ) -> Result<String, SourceError> {
        let waiting = async {
            loop {
                tokio::select! {
                    _ = self.child.wait() => {
                        // Reaped: its pid may be used by another process from now on.
                        self.ended = true;
                        return Err(ended_with(stderr).await);
                    }
                    () = sleep(Duration::from_millis(25)) => {
                        if let Some(socket) = read_socket(&profile.join(PORT_FILE)) {
                            return Ok(socket);
                        }
                    }
                }
            }
        };
        timeout(START, waiting).await.map_err(|_| crashed())?
    }

    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    /// `ws://127.0.0.1:<port><path>`, the socket of the DevTools.
    pub(crate) fn socket(&self) -> &str {
        &self.socket
    }

    /// Returns when the browser has ended on its own.
    pub(crate) async fn exited(&mut self) {
        let _ = self.child.wait().await;
        self.ended = true;
    }

    /// Kills the whole tree (also when the main process already ended) and waits for the process if
    /// it has not been reaped yet, so nothing of the browser is left.
    pub(crate) async fn end(mut self) {
        let _ = self.processes.kill_tree(self.pid);
        self.killed = true;
        if !self.ended {
            let _ = self.child.wait().await;
            self.ended = true;
        }
    }
}

/// What a browser that ended says: a missing sandbox, or nothing that we know.
async fn ended_with(stderr: &mut ChildStderr) -> SourceError {
    let mut said = String::new();
    let _ = stderr.take(SAID).read_to_string(&mut said).await;
    if NO_SANDBOX.iter().any(|words| said.contains(words)) {
        failure("crawl.sandbox_unavailable")
    } else {
        crashed()
    }
}

/// The socket from the file of the browser: the port on the first line, the path on the second.
pub(crate) fn read_socket(file: &Path) -> Option<String> {
    let text = fs::read_to_string(file).ok()?;
    let mut lines = text.lines();
    let port: u16 = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim();
    (!path.is_empty()).then(|| format!("ws://127.0.0.1:{port}{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arguments_are_exactly_those_of_the_design() {
        let all = arguments(Path::new("/tmp/xd-grabber-1"), 4321);
        let text: Vec<String> = all
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            text,
            [
                "--headless=new",
                "--user-data-dir=/tmp/xd-grabber-1",
                "--incognito",
                "--disable-extensions",
                "--disable-default-apps",
                "--disable-sync",
                "--disable-background-networking",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-quic",
                "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
                "--proxy-server=http://127.0.0.1:4321",
                "--proxy-bypass-list=<-loopback>",
                "--remote-debugging-port=0",
                "--remote-debugging-address=127.0.0.1",
                "about:blank",
            ]
        );
        assert!(!text.iter().any(|a| a.contains("no-sandbox")));
    }

    #[test]
    fn a_profile_is_new_each_time_and_goes_with_its_content() {
        let base = tempfile::tempdir().unwrap();
        let (first, second) = (
            Profile::create(base.path()).unwrap(),
            Profile::create(base.path()).unwrap(),
        );
        assert_ne!(first.path(), second.path());
        assert!(
            first
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(PREFIX)
        );
        fs::write(first.path().join("Cookies"), b"x").unwrap();
        let kept = first.path().to_path_buf();
        drop(first);
        assert!(!kept.exists());
        assert!(second.path().exists());
        drop(second);
        assert_eq!(fs::read_dir(base.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_profile_that_is_gone_is_no_error() {
        let base = tempfile::tempdir().unwrap();
        let profile = Profile::create(base.path()).unwrap();
        fs::remove_dir_all(profile.path()).unwrap();
        drop(profile);
    }

    #[test]
    fn the_socket_is_read_from_the_two_lines_of_the_file() {
        let base = tempfile::tempdir().unwrap();
        let file = base.path().join(PORT_FILE);
        assert_eq!(read_socket(&file), None);
        fs::write(&file, "43210\n").unwrap();
        assert_eq!(read_socket(&file), None);
        fs::write(&file, "43210\n\n").unwrap();
        assert_eq!(read_socket(&file), None);
        fs::write(&file, "port\n/devtools/browser/x\n").unwrap();
        assert_eq!(read_socket(&file), None);
        fs::write(&file, "43210\n/devtools/browser/abc\n").unwrap();
        assert_eq!(
            read_socket(&file).as_deref(),
            Some("ws://127.0.0.1:43210/devtools/browser/abc")
        );
    }

    fn short_browser() -> (Browser, Arc<xd_platform_os::fake::FakeProcesses>) {
        let child = Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        let fake = Arc::new(xd_platform_os::fake::FakeProcesses::answering([]));
        let browser = Browser {
            child,
            pid,
            socket: String::new(),
            processes: Arc::clone(&fake) as Arc<dyn Processes>,
            drain: None,
            ended: false,
            killed: false,
        };
        (browser, fake)
    }

    #[tokio::test]
    async fn end_kills_the_tree_also_after_the_browser_exited() {
        let (mut browser, fake) = short_browser();
        let pid = browser.pid();
        browser.exited().await;
        assert!(browser.ended);
        browser.end().await;
        assert_eq!(*fake.killed.lock().unwrap(), [pid]);
    }

    #[tokio::test]
    async fn drop_kills_the_tree_also_after_the_browser_exited() {
        let (mut browser, fake) = short_browser();
        let pid = browser.pid();
        browser.exited().await;
        assert!(browser.ended);
        drop(browser);
        assert_eq!(*fake.killed.lock().unwrap(), [pid]);
    }

    #[tokio::test]
    async fn end_kills_and_reaps_when_not_yet_ended() {
        let (browser, fake) = short_browser();
        let pid = browser.pid();
        browser.end().await;
        assert_eq!(*fake.killed.lock().unwrap(), [pid]);
    }
}
