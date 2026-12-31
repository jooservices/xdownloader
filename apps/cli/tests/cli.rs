//! The command line as a user runs it, against a stand-in for the engine (examples/fake-engine.rs).
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::Duration;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tempfile::TempDir;

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The stand-in for the engine program. `cargo test` builds the examples, but a run that builds
/// only the tests (as the coverage run does) does not, so it is built here when it is missing.
fn fake_engine() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let bin = PathBuf::from(env!("CARGO_BIN_EXE_xdl"));
        let profile = bin.parent().unwrap();
        let program = profile
            .join("examples")
            .join(format!("fake-engine{}", std::env::consts::EXE_SUFFIX));
        if !program.is_file() {
            let cargo = std::env::var_os("CARGO").unwrap();
            let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
            let mut build = Command::new(cargo);
            build.args(["build", "--example", "fake-engine", "--manifest-path"]);
            build
                .arg(manifest)
                .arg("--target-dir")
                .arg(profile.parent().unwrap());
            if profile.ends_with("release") {
                build.arg("--release");
            }
            assert!(build.status().unwrap().success());
        }
        program
    })
    .clone()
}

/// A home folder; its engine process is killed when the test ends.
struct Home(TempDir);

impl Home {
    fn new() -> Self {
        Self(TempDir::new().unwrap())
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn command(&self, words: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_xdl"));
        command.env("XDOWNLOADER_HOME", self.path()).args(words);
        command.env("XDL_ENGINE", fake_engine());
        command
    }

    fn xdl(&self, words: &[&str]) -> Output {
        capture(&mut self.command(words))
    }

    fn idman(&self, words: &[&str]) -> Output {
        self.idman_with_engine_flags(words, true, true)
    }

    fn idman_with_engine_flags(
        &self,
        words: &[&str],
        default_root: bool,
        main_queue: bool,
    ) -> Output {
        self.idman_with_engine_root(words, default_root, main_queue, None)
    }

    fn idman_with_engine_root(
        &self,
        words: &[&str],
        default_root: bool,
        main_queue: bool,
        root: Option<&Path>,
    ) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_idman"));
        command
            .env("XDOWNLOADER_HOME", self.path())
            .env("XDL_ENGINE", fake_engine())
            .env("XDL_TEST_DEFAULT_ROOT", default_root.to_string())
            .env("XDL_TEST_MAIN_QUEUE", main_queue.to_string())
            .args(words);
        if cfg!(windows) {
            command.env("XDL_TEST_ROOT", "C:\\");
        }
        if let Some(root) = root {
            command.env("XDL_TEST_ROOT", root);
        }
        capture(&mut command)
    }

    fn port(&self) -> Option<u16> {
        let text = std::fs::read_to_string(self.path().join("engine.json")).ok()?;
        let file: Value = serde_json::from_str(&text).ok()?;
        u16::try_from(file["port"].as_u64()?).ok()
    }

    /// One request to the stand-in, outside the command line; the answer body as JSON.
    fn fetch(&self, path: &str) -> Value {
        let port = self.port().unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {KEY}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let body = answer.split("\r\n\r\n").nth(1).unwrap();
        serde_json::from_str(body).unwrap()
    }

    /// What the stand-in has seen: `METHOD path?query idempotency-key`.
    fn seen(&self) -> Vec<String> {
        let log = self.fetch("/__log");
        log.as_array()
            .unwrap()
            .iter()
            .map(|l| l.as_str().unwrap().to_owned())
            .collect()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let home = self.path();
        let _ = std::fs::write(home.join("stop"), "");
        let Ok(mut system) = System::new() else {
            return;
        };
        loop {
            let pids = engines_for_home(&mut system, home);
            if pids.is_empty() {
                return;
            }
            for pid in pids {
                if let Some(engine) = system.process(pid) {
                    engine.kill();
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn engines_for_home(system: &mut System, home: &Path) -> Vec<Pid> {
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::everything().without_tasks(),
    );
    let name = format!("fake-engine{}", std::env::consts::EXE_SUFFIX);
    system
        .processes()
        .iter()
        .filter(|(_, process)| {
            process.exe().and_then(Path::file_name) == Some(std::ffi::OsStr::new(&name))
                && process
                    .cmd()
                    .windows(2)
                    .any(|args| args[0] == "--home" && args[1] == home.as_os_str())
        })
        .map(|(pid, _)| *pid)
        .collect()
}

/// Runs the command with its output in files, not pipes: an engine that xdl starts keeps the handles
/// it inherited, and on Windows a pipe would not end until that engine ends.
fn capture(command: &mut Command) -> Output {
    let dir = TempDir::new().unwrap();
    let (out, err) = (dir.path().join("out"), dir.path().join("err"));
    command.stdout(std::fs::File::create(&out).unwrap());
    command.stderr(std::fs::File::create(&err).unwrap());
    let status = command.status().unwrap();
    Output {
        status,
        stdout: std::fs::read(out).unwrap(),
        stderr: std::fs::read(err).unwrap(),
    }
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n")
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap()
}

fn idman_allowed_folder(home: &Home) -> (String, &'static str) {
    if cfg!(windows) {
        ("C:\\Temp".to_owned(), "Temp")
    } else {
        (
            home.path().join("downloads").to_string_lossy().into_owned(),
            "",
        )
    }
}

fn assert_idman_download(item: &Value, expected_folder: &str) {
    assert_eq!(item["url"], "https://a.com/x.zip");
    assert_eq!(item["desired_state"], "paused");
    assert_eq!(item["state"], "paused");
    assert_eq!(item["on_duplicate"], "skip");
    assert_eq!(item["target"]["root"], "r1");
    assert_eq!(item["target"]["name"], "y.zip");
    assert_eq!(item["target"]["folder"], expected_folder);
}

#[test]
fn test_ac1_idman_adds_a_paused_download_with_its_folder_and_name() {
    let home = Home::new();
    let (folder, expected_folder) = idman_allowed_folder(&home);
    let output = home.idman(&[
        "/d",
        "https://a.com/x.zip",
        "/p",
        &folder,
        "/f",
        "y.zip",
        "/n",
        "/a",
    ]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    let page = home.fetch("/api/v1/downloads?limit=100");
    assert_idman_download(&page["items"][0], expected_folder);
}

#[test]
fn test_ac1_idman_quits_the_engine_after_success() {
    let home = Home::new();
    let output = home.idman(&["/d", "https://a.com/x.zip", "/q"]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    let page = home.fetch("/api/v1/downloads?limit=100");
    assert_eq!(page["items"][0]["extras"]["when_done"], "quit");
}

#[test]
fn test_ac1_idman_sets_a_name_in_the_default_allowed_folder() {
    let home = Home::new();
    let output = home.idman(&["/d", "https://a.com/x.zip", "/f", "y.zip"]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    let page = home.fetch("/api/v1/downloads?limit=100");
    assert_eq!(page["items"][0]["target"]["root"], "r1");
    assert_eq!(page["items"][0]["target"]["folder"], "");
    assert_eq!(page["items"][0]["target"]["name"], "y.zip");
}

#[test]
fn test_ac1_idman_starts_the_main_queue() {
    let home = Home::new();
    let output = home.idman(&["/s"]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    let seen = home.seen();
    assert!(
        seen.iter()
            .any(|line| line.starts_with("GET /api/v1/queues?")),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|line| line.starts_with("PATCH /api/v1/queues/main?")),
        "{seen:?}"
    );
}

#[test]
fn test_ac2_idman_rejects_a_missing_default_root_without_adding() {
    let home = Home::new();
    let output =
        home.idman_with_engine_flags(&["/d", "https://a.com/x.zip", "/f", "y.zip"], false, true);
    assert_eq!(code(&output), 2, "{}", err(&output));
    assert!(err(&output).contains("no default allowed folder"));
    assert_eq!(home.fetch("/api/v1/downloads?limit=100")["total"], 0);
}

#[test]
fn test_ac2_idman_reports_a_missing_main_queue_without_patching() {
    let home = Home::new();
    let output = home.idman_with_engine_flags(&["/s"], true, false);
    assert_eq!(code(&output), 4, "{}", err(&output));
    let seen = home.seen();
    assert!(
        !seen
            .iter()
            .any(|line| line.starts_with("PATCH /api/v1/queues/main?")),
        "{seen:?}"
    );
}

#[test]
fn test_ac2_idman_names_the_unsupported_switch_without_adding() {
    let home = Home::new();
    let output = home.idman(&["/d", "https://a.com/x.zip", "/h"]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("/h"), "{}", err(&output));
    assert!(home.port().is_none(), "the engine was started for /h");
}

#[test]
fn test_ac1_idman_rejects_a_folder_outside_allowed_roots_with_code_2() {
    let home = Home::new();
    let folder = home.path().parent().unwrap().join("outside");
    let folder = folder.to_string_lossy().into_owned();
    let output = home.idman_with_engine_root(
        &["/d", "https://a.com/x.zip", "/p", &folder],
        true,
        true,
        Some(home.path()),
    );
    assert_eq!(code(&output), 2, "{}", err(&output));
    assert!(err(&output).contains("not inside an allowed folder"));
    let page = home.fetch("/api/v1/downloads?limit=100");
    assert_eq!(page["total"], 0);
}

#[test]
fn it_adds_a_link_and_waits_until_the_file_is_complete() {
    let home = Home::new();
    let output = home.xdl(&["add", "http://files.test/big.bin", "--wait"]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert_eq!(out(&output), "d1\n");
    assert!(err(&output).contains("100%"), "{}", err(&output));
    assert!(err(&output).contains("40%"), "{}", err(&output));
    let list = home.xdl(&["list"]);
    assert_eq!(out(&list), "d1\tcompleted\t100%\tbig.bin\n");
}

#[test]
fn it_starts_the_engine_when_none_runs() {
    let home = Home::new();
    assert!(home.port().is_none());
    let output = home.xdl(&["list"]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert_eq!(out(&output), "");
    assert!(home.port().is_some());
}

#[test]
fn it_uses_the_engine_that_runs_and_replaces_a_stale_engine_file() {
    let home = Home::new();
    std::fs::write(
        home.path().join("engine.json"),
        r#"{"port":1,"pid":1,"version":"0"}"#,
    )
    .unwrap();
    std::fs::write(home.path().join("engine.key"), KEY).unwrap();
    assert_eq!(code(&home.xdl(&["list"])), 0);
    let port = home.port().unwrap();
    assert_ne!(port, 1);
    assert_eq!(code(&home.xdl(&["list"])), 0);
    assert_eq!(home.port(), Some(port));
}

#[test]
fn it_shows_the_code_and_one_sentence_of_a_failed_download() {
    let home = Home::new();
    let output = home.xdl(&["add", "http://files.test/missing.bin", "--wait"]);
    assert_eq!(code(&output), 1);
    let text = err(&output);
    assert!(
        text.contains("source.missing: The link does not lead to a file any more.\n"),
        "{text}"
    );
}

#[test]
fn it_shows_the_error_of_a_link_that_is_refused() {
    let home = Home::new();
    let output = home.xdl(&["add", "http://files.test/invalid"]);
    assert_eq!(code(&output), 1);
    assert_eq!(err(&output), "link.invalid: The link cannot be used.\n");
    assert_eq!(out(&output), "");
}

#[test]
fn it_pauses_resumes_and_removes() {
    let home = Home::new();
    home.xdl(&["add", "http://files.test/a.bin"]);
    assert_eq!(code(&home.xdl(&["pause", "d1"])), 0);
    assert_eq!(out(&home.xdl(&["list"])), "d1\tpaused\t  0%\ta.bin\n");
    assert_eq!(code(&home.xdl(&["resume", "d1"])), 0);
    assert!(out(&home.xdl(&["list"])).starts_with("d1\trunning\t"));
    let removed = home.xdl(&["remove", "d1", "--files=trash"]);
    assert_eq!(code(&removed), 0, "{}", err(&removed));
    assert_eq!(out(&home.xdl(&["list"])), "");
    let seen = home.seen();
    assert!(
        seen.iter()
            .any(|l| l.starts_with("DELETE /api/v1/downloads/d1?files=trash ")),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|l| l.starts_with("PATCH /api/v1/downloads/d1? ")),
        "{seen:?}"
    );
    assert_eq!(home.fetch("/api/v1/downloads")["total"], 0);
}

#[test]
fn it_removes_without_files_option() {
    let home = Home::new();
    home.xdl(&["add", "http://files.test/a.bin"]);
    assert_eq!(code(&home.xdl(&["remove", "d1"])), 0);
    let seen = home.seen();
    assert!(
        seen.iter()
            .any(|l| l.starts_with("DELETE /api/v1/downloads/d1? ")),
        "{seen:?}"
    );
}

#[test]
fn it_says_when_a_download_does_not_exist() {
    let home = Home::new();
    for words in [["pause", "x9"], ["resume", "x9"], ["remove", "x9"]] {
        let output = home.xdl(&words);
        assert_eq!(code(&output), 4);
        assert_eq!(
            err(&output),
            "download.missing: There is no download with this id.\n"
        );
    }
}

#[test]
fn it_lists_every_page() {
    let home = Home::new();
    for name in ["a", "b", "c"] {
        home.xdl(&["add", &format!("http://files.test/{name}.bin")]);
    }
    let list = out(&home.xdl(&["list"]));
    assert_eq!(list.lines().count(), 3, "{list}");
    assert!(list.contains("d3\trunning\t  0%\tc.bin"), "{list}");
    let seen = home.seen();
    assert!(
        seen.iter()
            .any(|l| l.starts_with("GET /api/v1/downloads?limit=100&cursor=2 ")),
        "{seen:?}"
    );
}

#[test]
fn it_sends_a_new_idempotency_key_with_every_add() {
    let home = Home::new();
    home.xdl(&["add", "http://files.test/a.bin"]);
    home.xdl(&["add", "http://files.test/a.bin"]);
    let keys: Vec<String> = home
        .seen()
        .iter()
        .filter(|l| l.starts_with("POST "))
        .map(|l| l.rsplit(' ').next().unwrap().to_owned())
        .collect();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0].len(), 32);
    assert_ne!(keys[0], keys[1]);
}

#[test]
fn it_puts_the_connections_in_the_plan_and_the_folder_in_the_target() {
    let home = Home::new();
    let root = format!(
        "{}/downloads",
        home.path().to_string_lossy().replace('\\', "/")
    );
    let inside = format!("{root}/films/new");
    let output = home.xdl(&[
        "add",
        "http://files.test/a.bin",
        "--connections",
        "4",
        "--to",
        &inside,
    ]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    let item = home.fetch("/api/v1/downloads/d1");
    assert_eq!(item["plan"]["connections"], 4);
    assert_eq!(item["target"]["root"], "r1");
    assert_eq!(item["target"]["folder"], "films/new");
    home.xdl(&["add", "http://files.test/b.bin", "--to", &root]);
    assert_eq!(home.fetch("/api/v1/downloads/d2")["target"]["folder"], "");
}

#[test]
fn it_refuses_a_folder_outside_the_allowed_ones_with_code_2() {
    let home = Home::new();
    let other = TempDir::new().unwrap();
    let outside = other.path().to_string_lossy().into_owned();
    for dir in [outside.as_str(), ""] {
        let output = home.xdl(&["add", "http://files.test/a.bin", "--to", dir]);
        assert_eq!(code(&output), 2);
        assert!(
            err(&output).contains("is not inside an allowed folder"),
            "{}",
            err(&output)
        );
    }
    assert_eq!(home.fetch("/api/v1/downloads")["total"], 0);
}

#[test]
fn it_exits_with_2_for_wrong_words_and_does_not_start_the_engine() {
    let home = Home::new();
    let wrong: [&[&str]; 6] = [
        &[],
        &["fetch"],
        &["add"],
        &["add", "a", "b"],
        &["list", "--wait"],
        &["pause"],
    ];
    for words in wrong {
        let output = home.xdl(words);
        assert_eq!(code(&output), 2, "{words:?}");
        assert!(err(&output).contains("Usage: xdl"), "{}", err(&output));
    }
    assert!(
        home.port().is_none(),
        "a wrong use must not start the engine"
    );
}

#[test]
fn it_prints_the_downloads_as_one_json_document() {
    let home = Home::new();
    for name in ["a", "b", "c"] {
        home.xdl(&["add", &format!("http://files.test/{name}.bin")]);
    }
    let output = home.xdl(&["list", "--json"]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    let page: Value = serde_json::from_str(&out(&output)).unwrap();
    assert_eq!(page["total"], 3);
    assert_eq!(page["next"], Value::Null);
    let names: Vec<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["a.bin", "b.bin", "c.bin"]);
}

#[test]
fn it_exits_with_3_when_there_is_no_home_folder() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xdl"));
    command.arg("list");
    for name in ["XDOWNLOADER_HOME", "HOME", "USERPROFILE", "LOCALAPPDATA"] {
        command.env_remove(name);
    }
    let output = capture(&mut command);
    assert_eq!(code(&output), 3);
    assert!(
        err(&output).contains("there is no home folder"),
        "{}",
        err(&output)
    );
}

#[test]
fn it_exits_with_3_when_the_engine_cannot_be_started() {
    let home = TempDir::new().unwrap();
    let output = capture(
        Command::new(env!("CARGO_BIN_EXE_xdl"))
            .arg("list")
            .env("XDOWNLOADER_HOME", home.path())
            .env("XDL_ENGINE", home.path().join("no-such-program")),
    );
    assert_eq!(code(&output), 3);
    assert!(
        err(&output).starts_with("The engine cannot be reached: "),
        "{}",
        err(&output)
    );
}

#[test]
fn it_finds_the_engine_in_the_default_home_folder() {
    let home = Home::new();
    let output = capture(
        Command::new(env!("CARGO_BIN_EXE_xdl"))
            .arg("list")
            .env("XDL_ENGINE", fake_engine())
            .env("XDOWNLOADER_HOME", home.path()),
    );
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert!(home.port().is_some());
}

#[cfg(unix)]
fn interrupt(child: &std::process::Child) {
    let sent = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
}

#[cfg(unix)]
#[test]
fn ctrl_c_ends_the_wait_with_code_130_and_leaves_the_download_to_the_engine() {
    let home = Home::new();
    let mut child = home
        .command(&["add", "http://files.test/slow.bin", "--wait"])
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0_u8; 1];
    child
        .stderr
        .as_mut()
        .unwrap()
        .read_exact(&mut first)
        .unwrap();
    interrupt(&child);
    let output = child.wait_with_output().unwrap();
    assert_eq!(code(&output), 130);
    assert!(err(&output).contains("Interrupted"), "{}", err(&output));
    assert_eq!(home.fetch("/api/v1/downloads")["total"], 1);
}

#[test]
fn it_names_a_failure_that_has_no_code() {
    let home = Home::new();
    let output = home.xdl(&["add", "http://files.test/nocode.bin", "--wait"]);
    assert_eq!(code(&output), 1);
    assert!(
        err(&output).contains("download.failed: The download failed.\n"),
        "{}",
        err(&output)
    );
}

#[test]
fn it_reports_an_answer_of_a_shape_it_does_not_know() {
    let home = Home::new();
    home.xdl(&["list"]);
    for shape in ["page", "item"] {
        std::fs::write(home.path().join("broken"), shape).unwrap();
        for words in [
            &["list"][..],
            &["add", "http://files.test/a.bin", "--to", "/x"],
            &["add", "http://files.test/a.bin"],
        ] {
            let output = home.xdl(words);
            assert_eq!(code(&output), 1, "{shape} {words:?}");
            assert_eq!(
                err(&output),
                "http.200: The engine answered with status 200.\n"
            );
        }
    }
}

#[test]
fn it_exits_with_3_when_the_engine_hangs_up() {
    let home = Home::new();
    home.xdl(&["list"]);
    std::fs::write(home.path().join("cut"), "").unwrap();
    let output = home.xdl(&["list"]);
    assert_eq!(code(&output), 3, "{}", err(&output));
    assert!(
        err(&output).starts_with("The engine cannot be reached: "),
        "{}",
        err(&output)
    );
}

/// The answer of a verb that the stand-in echoes, as JSON.
fn echoed(output: &Output) -> Value {
    assert_eq!(code(output), 0, "{}", err(output));
    serde_json::from_str(out(output).trim()).unwrap()
}

#[test]
fn test_ac2_a_near_command_is_named_and_the_code_is_2() {
    let home = Home::new();
    let output = home.xdl(&["ad", "https://a.com/x"]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("add?"), "{}", err(&output));
    assert!(
        home.port().is_none(),
        "the engine was started for a wrong word"
    );
}

#[test]
fn test_ac2_a_near_verb_and_a_near_value_are_named_and_the_code_is_2() {
    let home = Home::new();
    for (words, near) in [
        (&["queue", "crate"][..], "create?"),
        (&["show", "d1", "--part", "logs"], "log?"),
        (&["open", "d1", "--folde"], "--folder"),
    ] {
        let output = home.xdl(words);
        assert_eq!(code(&output), 2, "{words:?}");
        assert!(err(&output).contains(near), "{words:?}: {}", err(&output));
    }
}

#[test]
fn it_sends_the_words_of_a_verb_as_path_query_and_body() {
    let home = Home::new();
    let found = echoed(&home.xdl(&["queue", "create", "--set", "name=Night", "--set", "limit=3"]));
    assert_eq!(found["method"], "POST");
    assert_eq!(found["route"], "/queues");
    assert_eq!(
        found["body"],
        serde_json::json!({"name": "Night", "limit": 3})
    );
    let found = echoed(&home.xdl(&["category", "list", "--query", "limit=5", "--query", "q=a b"]));
    assert_eq!(found["query"], "limit=5&q=a%20b");
    let found = echoed(&home.xdl(&[
        "lane",
        "set-rules",
        "--json",
        r#"{"rules": []}"#,
        "--set",
        "x=1",
    ]));
    assert_eq!(found["body"], serde_json::json!({"rules": [], "x": 1}));
    assert_eq!(found["method"], "PUT");
}

#[test]
fn it_sends_the_revision_that_the_user_gives_or_the_engine_reads_out() {
    let home = Home::new();
    let given = echoed(&home.xdl(&[
        "queue",
        "change",
        "q1",
        "--if-match",
        "\"3\"",
        "--set",
        "name=x",
    ]));
    assert_eq!(given["if_match"], "\"3\"");
    assert_eq!(given["route"], "/queues/q1");
    let read = echoed(&home.xdl(&["settings", "set", "core", "--set", "tries=5"]));
    assert_eq!(read["if_match"], "\"7\"");
    assert_eq!(read["body"], serde_json::json!({"tries": 5}));
    let none = echoed(&home.xdl(&["queue", "order", "q1", "--json", r#"{"ids": []}"#]));
    assert_eq!(none["if_match"], "");
}

#[test]
fn it_says_nothing_for_an_answer_without_a_body() {
    let home = Home::new();
    let output = home.xdl(&["queue", "remove", "q1"]);
    assert_eq!((code(&output), out(&output).as_str()), (0, ""));
    let output = home.xdl(&["category", "untag", "a/b"]);
    assert_eq!((code(&output), out(&output).as_str()), (0, ""));
    let seen = home.seen();
    assert!(
        seen.iter()
            .any(|l| l.starts_with("DELETE /api/v1/queues/q1? ")),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|l| l.starts_with("DELETE /api/v1/tags/a%2Fb? ")),
        "{seen:?}"
    );
}

#[test]
fn it_refuses_a_pair_or_a_document_that_is_wrong_with_code_2() {
    let home = Home::new();
    for (words, part) in [
        (
            &["queue", "create", "--set", "name"][..],
            "name is not KEY=VALUE",
        ),
        (&["queue", "list", "--query", "a"], "a is not KEY=VALUE"),
        (&["queue", "create", "--json", "{"], "--json is not JSON"),
        (
            &["queue", "create", "--json", "[1]", "--set", "a=1"],
            "--set needs --json to be an object",
        ),
    ] {
        let output = home.xdl(words);
        assert_eq!(code(&output), 2, "{words:?}");
        assert_eq!(err(&output).trim(), part, "{words:?}");
    }
}

#[test]
fn it_shows_a_download_and_its_parts() {
    let home = Home::new();
    home.xdl(&["add", "http://files.test/a.bin"]);
    let whole = echoed(&home.xdl(&["show", "d1"]));
    assert_eq!(whole["id"], "d1");
    let part = echoed(&home.xdl(&["show", "d1", "--part", "diagnosis"]));
    assert_eq!(part["route"], "/downloads/d1/diagnosis");
    let output = home.xdl(&["show", "x9"]);
    assert_eq!(code(&output), 4);
}

#[test]
fn it_renames_finished_files_and_puts_the_names_back() {
    let home = Home::new();
    let output = home.xdl(&["rename", "--dry-run", "clip-{n}", "d1", "d2"]);
    assert_eq!(
        (code(&output), out(&output).as_str()),
        (
            0,
            "old-0.bin -> new-0.bin\nold-1.bin -> new-1.bin\nop_RENAME\n"
        ),
        "{}",
        err(&output)
    );
    assert!(
        home.seen()
            .iter()
            .any(|line| line.starts_with("POST /api/v1/operations?"))
    );
    let undone = home.xdl(&["rename", "--undo", "op_RENAME"]);
    assert_eq!(
        (code(&undone), out(&undone).as_str()),
        (
            0,
            "old-0.bin -> new-0.bin\nold-1.bin -> new-1.bin\nop_UNDO\n"
        ),
        "{}",
        err(&undone)
    );
    assert!(
        home.seen()
            .iter()
            .any(|line| line.starts_with("POST /api/v1/operations/op%5FRENAME/reversals?"))
    );
}

#[test]
fn it_opens_the_file_or_the_folder() {
    let home = Home::new();
    for (words, seen) in [
        (
            &["open", "d1"][..],
            r#"POST /api/v1/downloads/d1/openings? "#,
        ),
        (
            &["open", "d1", "--folder", "--accept-risk"],
            r#"POST /api/v1/downloads/d1/openings? "#,
        ),
    ] {
        let output = home.xdl(words);
        assert_eq!(
            (code(&output), out(&output).as_str()),
            (0, ""),
            "{}",
            err(&output)
        );
        assert!(home.seen().iter().any(|l| l.starts_with(seen)));
    }
}

#[test]
fn it_prints_the_events_until_the_stream_ends() {
    let home = Home::new();
    let output = home.xdl(&["watch", "--kinds", "a,b", "--after", "7"]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    let text = out(&output);
    assert!(
        text.starts_with("id: 1\nevent: event\ndata: kinds=a%2Cb\n\nid: 2\n"),
        "{text}"
    );
    assert!(text.ends_with("\n\n"));
}

#[test]
fn it_exits_with_3_when_a_verb_cannot_reach_the_engine() {
    let home = Home::new();
    home.xdl(&["list"]);
    std::fs::write(home.path().join("cut"), "").unwrap();
    for words in [&["queue", "list"][..], &["watch"]] {
        let output = home.xdl(words);
        assert_eq!(code(&output), 3, "{words:?}: {}", err(&output));
    }
}

#[test]
fn test_ac1_each_failure_class_ends_with_its_code() {
    let home = Home::new();
    let engine_less = Home::new();
    let cases: [(&Home, &[&str], i32); 5] = [
        (
            &home,
            &["add", "http://files.test/missing.bin", "--wait"],
            1,
        ),
        (&home, &["add", "http://a/b", "--connections", "0"], 2),
        (&home, &["pause", "x9"], 4),
        (&home, &["add", "http://files.test/forbidden.bin"], 5),
        (&engine_less, &["list"], 3),
    ];
    for (place, words, expected) in cases {
        let mut command = place.command(words);
        if expected == 3 {
            command.env("XDL_ENGINE", "no-such-engine-program");
        }
        let output = capture(&mut command);
        assert_eq!(code(&output), expected, "{words:?}: {}", err(&output));
        assert!(!out(&output).contains("{"), "{words:?}");
    }
}

#[test]
fn test_ac2_list_json_is_one_document_of_a_download_page_on_stdout_only() {
    let home = Home::new();
    home.xdl(&["add", "http://files.test/a.bin"]);
    let output = home.xdl(&["list", "--json"]);
    assert_eq!((code(&output), err(&output).as_str()), (0, ""));
    let text = out(&output);
    assert_eq!(text.trim_end().lines().count(), 1, "{text}");
    let page: Value = serde_json::from_str(&text).unwrap();
    let mut keys: Vec<&str> = page
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["items", "next", "total"]);
    assert!(page["total"].is_u64() && page["next"].is_null());
    assert_eq!(page["items"][0]["name"], "a.bin");
}
