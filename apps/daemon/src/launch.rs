//! What the icon does: find the engine that runs or start one, and open the Web UI.
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use xd_runtime::{EngineFile, StartError, address, open_browser, preflight, show, system_os};

const PAGE: &str = include_str!("../assets/failed.html");
const TICK: Duration = Duration::from_millis(25);

/// Opens the Web UI of the engine on a port; the error is the code of the system.
type Opener<'a> = &'a dyn Fn(u16) -> Result<(), String>;

/// Checks whether `home` can start a new engine or already has one.
type Preflight<'a> = &'a dyn Fn(&Path) -> Result<(), StartError>;

/// Opens the Web UI of the engine that runs, or starts the engine and lets it open the Web UI.
/// Returns the address of the Web UI.
///
/// # Errors
/// Why the engine cannot start; see [`StartError`].
pub fn open_or_start(home: &Path) -> Result<String, StartError> {
    let open = |port| open_browser(&*system_os(), port);
    launch(home, &engine_program()?, &[], &open)
}

/// [`open_or_start`] without a browser: the Web UI is not opened by anyone.
///
/// # Errors
/// Why the engine cannot start; see [`StartError`].
pub fn start_quietly(home: &Path) -> Result<String, StartError> {
    launch(home, &engine_program()?, &["--no-browser"], &|_| Ok(()))
}

/// Writes `failed.html` in the home folder (in the temporary folder when that is not possible)
/// and opens it when `open_page` is set. Returns the place of the page.
pub fn show_failure(home: &Path, error: &StartError, open_page: bool) -> PathBuf {
    let text = page(&code(error), error, &show(&home.join("logs/engine.log")));
    let page = [
        home.join("failed.html"),
        std::env::temp_dir().join("xdownloader-failed.html"),
    ]
    .into_iter()
    .find(|place| std::fs::write(place, &text).is_ok())
    .unwrap_or_default();
    if open_page {
        let _ = system_os().open(&page);
    }
    page
}

/// The program of the engine: next to this one.
fn engine_program() -> Result<PathBuf, StartError> {
    let own = std::env::current_exe().map_err(StartError::Key)?;
    Ok(own.with_file_name(format!("xdownloader{}", std::env::consts::EXE_SUFFIX)))
}

fn launch(
    home: &Path,
    program: &Path,
    extra: &[&str],
    open: Opener<'_>,
) -> Result<String, StartError> {
    launch_with(home, &preflight, program, extra, open)
}

fn launch_with(
    home: &Path,
    check: Preflight<'_>,
    program: &Path,
    extra: &[&str],
    open: Opener<'_>,
) -> Result<String, StartError> {
    let port = match check(home) {
        Err(StartError::AlreadyRunning { port: 0 }) => wait_port(home)?,
        Err(StartError::AlreadyRunning { port }) => {
            let _ = open(port);
            port
        }
        Err(other) => return Err(other),
        Ok(()) => {
            let mut child = spawn(home, program, extra).map_err(StartError::Key)?;
            wait_started(home, &mut child)?
        }
    };
    Ok(address(port))
}

fn spawn(home: &Path, program: &Path, extra: &[&str]) -> io::Result<Child> {
    let mut command = Command::new(program);
    command
        .arg("--home")
        .arg(home)
        .args(extra)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach(&mut command);
    command.spawn()
}

/// No console window on Windows.
#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
}

/// Its own process group, so Ctrl+C in a terminal does not end the engine.
#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

/// The port of an engine that is starting, from its `engine.json`.
fn wait_port(home: &Path) -> Result<u16, StartError> {
    loop {
        if let Some(engine) = EngineFile::read(home) {
            return Ok(engine.port);
        }
        std::thread::sleep(TICK);
    }
}

/// The port of the engine that `child` is. When the child ends, another engine won the race and
/// its port is taken instead.
fn wait_started(home: &Path, child: &mut Child) -> Result<u16, StartError> {
    loop {
        match EngineFile::read(home) {
            Some(engine) if engine.pid == child.id() => return Ok(engine.port),
            _ => {}
        }
        match child.try_wait() {
            Ok(Some(status)) => return ended(home, status),
            Ok(None) => {}
            Err(why) => return Err(StartError::Key(why)),
        }
        std::thread::sleep(TICK);
    }
}

fn ended(home: &Path, status: std::process::ExitStatus) -> Result<u16, StartError> {
    if status.code() == Some(3) {
        return wait_port(home);
    }
    Err(StartError::Key(io::Error::other(format!(
        "the engine ended with {status}"
    ))))
}

/// The code of a failure, for the page and for the one who reads it.
fn code(error: &StartError) -> String {
    match error {
        StartError::AlreadyRunning { .. } => "engine.running".into(),
        StartError::PortTaken => "port.taken".into(),
        StartError::Store(store) => store.code().into(),
        _ => "engine.failed".into(),
    }
}

/// What to do about a code.
fn advice(code: &str) -> &'static str {
    match code {
        "store.damaged" => {
            "The database engine.db is damaged. Close other copies of xDownloader, move engine.db away or restore a backup, then use the icon again."
        }
        "store.newer" => "The data was written by a newer xDownloader. Install the newest version.",
        "store.busy" => "Another program holds the database. Close it and use the icon again.",
        "disk.full" => "The disk is full. Free some space and use the icon again.",
        "port.taken" => "No port from 17480 to 17489 is free. Close the programs that use them.",
        _ => "Read the log, fix the cause and use the icon again.",
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn page(code: &str, error: &StartError, log: &str) -> String {
    let what = format!("{} {error}", advice(code));
    PAGE.replace("{code}", &escape(code))
        .replace("{what}", &escape(&what))
        .replace("{log}", &escape(log))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use xd_runtime::acquire;

    fn engine_json(home: &Path, port: u16, pid: u32) {
        let text = format!(r#"{{"port":{port},"pid":{pid},"version":"1"}}"#);
        std::fs::write(home.join("engine.json"), text).unwrap();
    }

    /// An opener that writes down the ports it was asked to open.
    fn recorder(ports: &RefCell<Vec<u16>>) -> impl Fn(u16) -> Result<(), String> + '_ {
        |port| {
            ports.borrow_mut().push(port);
            Ok(())
        }
    }

    #[test]
    fn a_running_engine_is_opened_and_not_started_again() {
        let home = tempfile::tempdir().unwrap();
        let _lock = acquire(home.path()).unwrap();
        engine_json(home.path(), 17481, 1);
        let opened = RefCell::new(vec![]);
        let open = recorder(&opened);
        let found = launch(home.path(), Path::new("missing"), &[], &open).unwrap();
        assert_eq!(found, "http://127.0.0.1:17481/");
        assert_eq!(*opened.borrow(), [17481]);
    }

    #[test]
    fn a_browser_that_cannot_open_does_not_fail_the_icon() {
        let home = tempfile::tempdir().unwrap();
        let _lock = acquire(home.path()).unwrap();
        engine_json(home.path(), 17482, 1);
        let open = |_| Err("os.unsupported".to_string());
        let found = launch(home.path(), Path::new("missing"), &[], &open);
        assert_eq!(found.unwrap(), "http://127.0.0.1:17482/");
    }

    #[test]
    fn an_engine_that_is_starting_opens_the_browser_itself() {
        let home = tempfile::tempdir().unwrap();
        let _lock = acquire(home.path()).unwrap();
        let (checked_tx, checked_rx) = std::sync::mpsc::sync_channel(1);
        let later = home.path().to_path_buf();
        let writer = std::thread::spawn(move || {
            checked_rx.recv().unwrap();
            engine_json(&later, 17483, 1);
        });
        let check = |dir: &Path| {
            let state = preflight(dir);
            assert!(matches!(state, Err(StartError::AlreadyRunning { port: 0 })));
            checked_tx.send(()).unwrap();
            state
        };
        let opened = RefCell::new(vec![]);
        let open = recorder(&opened);
        let found = launch_with(home.path(), &check, Path::new("missing"), &[], &open).unwrap();
        writer.join().unwrap();
        assert!(opened.borrow().is_empty());
        assert_eq!(found, "http://127.0.0.1:17483/");
    }

    #[test]
    fn an_engine_file_releases_a_waiting_icon() {
        let home = tempfile::tempdir().unwrap();
        let home_path = home.path().to_path_buf();
        let (entered, waiting) = std::sync::mpsc::sync_channel(0);
        let waiter = std::thread::spawn(move || {
            entered.send(()).unwrap();
            wait_port(&home_path)
        });
        waiting.recv().unwrap();
        engine_json(home.path(), 17484, 1);
        assert_eq!(waiter.join().unwrap().unwrap(), 17484);
    }

    #[test]
    fn a_home_that_cannot_start_is_reported_without_a_process() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("engine.db"), "only text").unwrap();
        let result = launch(
            home.path(),
            Path::new("missing"),
            &[],
            &recorder(&RefCell::new(vec![])),
        );
        assert!(matches!(result, Err(StartError::Store(e)) if e.code() == "store.damaged"));
    }

    #[test]
    fn a_program_that_is_missing_is_an_error() {
        let home = tempfile::tempdir().unwrap();
        let result = launch(
            home.path(),
            Path::new("missing"),
            &[],
            &recorder(&RefCell::new(vec![])),
        );
        assert!(matches!(result, Err(StartError::Key(_))));
    }

    /// The test program itself: it refuses the words of the engine and ends at once.
    fn quitter() -> PathBuf {
        std::env::current_exe().unwrap()
    }

    #[test]
    fn an_engine_that_ends_at_once_is_an_error_with_its_status() {
        let home = tempfile::tempdir().unwrap();
        let result = launch(
            home.path(),
            &quitter(),
            &[],
            &recorder(&RefCell::new(vec![])),
        );
        let text = result.unwrap_err().to_string();
        assert!(text.contains("ended with"), "{text}");
    }

    /// Waits for standard input when a test starts it as a child.
    #[test]
    fn sleeper() {
        if std::env::var("XD_TEST_SLEEP").is_ok() {
            let mut input = String::new();
            std::io::stdin().read_line(&mut input).unwrap();
        }
    }

    #[test]
    fn a_started_engine_is_reported_when_its_process_exits_before_readiness() {
        let home = tempfile::tempdir().unwrap();
        let mut child = Command::new(quitter())
            .args(["--exact", "launch::tests::sleeper"])
            .env("XD_TEST_SLEEP", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let home_path = home.path().to_path_buf();
        let (entered, waiting) = std::sync::mpsc::sync_channel(0);
        let waiter = std::thread::spawn(move || {
            entered.send(()).unwrap();
            let result = wait_started(&home_path, &mut child);
            let status = child.wait().unwrap();
            (result, status)
        });
        waiting.recv().unwrap();
        use std::io::Write;
        input.write_all(b"finish\n").unwrap();
        let (result, status) = waiter.join().unwrap();
        assert!(status.success());
        assert!(result.unwrap_err().to_string().contains("ended with"));
    }

    #[test]
    fn the_exit_code_three_means_another_engine_runs() {
        let home = tempfile::tempdir().unwrap();
        engine_json(home.path(), 17485, 1);
        let status = exit_three();
        let port = ended(home.path(), status);
        assert_eq!(port.unwrap(), 17485);
    }

    /// An exit status with the code 3.
    fn exit_three() -> std::process::ExitStatus {
        let mut command = three_command();
        command.status().unwrap()
    }

    #[cfg(windows)]
    fn three_command() -> Command {
        let mut command = Command::new("cmd");
        command.args(["/C", "exit 3"]);
        command
    }

    #[cfg(not(windows))]
    fn three_command() -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", "exit 3"]);
        command
    }

    #[test]
    fn every_failure_has_a_code_and_a_hint() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("engine.db"), "only text").unwrap();
        let damaged = preflight(home.path()).unwrap_err();
        let all = [
            (StartError::PortTaken, "port.taken"),
            (StartError::AlreadyRunning { port: 1 }, "engine.running"),
            (StartError::Key(io::Error::other("x")), "engine.failed"),
            (StartError::Folder(io::Error::other("x")), "engine.failed"),
            (StartError::Listen(io::Error::other("x")), "engine.failed"),
            (StartError::WebDir(PathBuf::from("w")), "engine.failed"),
            (damaged, "store.damaged"),
        ];
        for (error, expected) in all {
            assert_eq!(code(&error), expected);
        }
        for known in [
            "store.damaged",
            "store.newer",
            "store.busy",
            "disk.full",
            "port.taken",
        ] {
            assert_ne!(advice(known), advice("other"), "{known}");
        }
    }

    #[test]
    fn the_failure_page_is_written_in_the_home_folder_with_the_log_path() {
        let home = tempfile::tempdir().unwrap();
        let place = show_failure(home.path(), &StartError::PortTaken, false);
        assert_eq!(place, home.path().join("failed.html"));
        let text = std::fs::read_to_string(&place).unwrap();
        assert!(text.contains("port.taken"));
        assert!(text.contains(&show(&home.path().join("logs/engine.log"))));
    }

    #[test]
    fn the_failure_page_is_handed_to_the_system_when_asked() {
        let home = tempfile::tempdir().unwrap();
        let place = show_failure(home.path(), &StartError::PortTaken, true);
        assert!(place.is_file());
    }

    #[test]
    fn the_icon_opens_a_running_engine_with_the_system() {
        let home = tempfile::tempdir().unwrap();
        let _lock = acquire(home.path()).unwrap();
        engine_json(home.path(), 17486, 1);
        let found = open_or_start(home.path()).unwrap();
        assert_eq!(found, "http://127.0.0.1:17486/");
    }

    #[test]
    fn a_home_that_cannot_be_written_gets_the_page_in_the_temporary_folder() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("file");
        std::fs::write(&file, "x").unwrap();
        let place = show_failure(&file.join("home"), &StartError::PortTaken, false);
        assert_eq!(place, std::env::temp_dir().join("xdownloader-failed.html"));
    }

    #[test]
    fn the_engine_program_is_next_to_the_icon() {
        let program = engine_program().unwrap();
        let name = format!("xdownloader{}", std::env::consts::EXE_SUFFIX);
        assert_eq!(program.file_name().unwrap().to_string_lossy(), name);
        assert_eq!(program.parent(), quitter().parent());
    }

    #[test]
    fn the_page_names_the_code_and_the_log_and_escapes_them() {
        let error = StartError::Key(io::Error::other("<b>"));
        let text = page("a&b", &error, "C:/logs/\"engine\".log");
        assert!(text.contains("a&amp;b"));
        assert!(text.contains("C:/logs/&quot;engine&quot;.log"));
        assert!(text.contains("&lt;b&gt;"));
        for left in ["{code}", "{what}", "{log}"] {
            assert!(!text.contains(left), "{left}");
        }
    }
}
