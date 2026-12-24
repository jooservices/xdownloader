//! Tab completion: the script that teaches a shell the words of `xdl`, and the answers it gets.
//!
//! The shell runs the program again at every Tab: `XDL_COMPLETE=<shell> xdl -- <words>` (clap_complete).
//! Commands and options are fixed words. The ids of the downloads come from `xdl list --json`, which is
//! only run while an engine answers on its port and for at most 300 ms: Tab never starts an engine and
//! never waits for one.
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use clap::{Arg, ArgMatches, Command};
use clap_complete::engine::CompletionCandidate;
use clap_complete::env::{Bash, CompleteEnv, EnvCompleter, Fish, Powershell, Zsh};
use serde::Deserialize;

/// The environment variable that makes the program answer a shell instead of doing its work.
const VAR: &str = "XDL_COMPLETE";
/// The name of the program for the shells.
const BIN: &str = "xdl";
/// The shells there is a script for.
const SHELLS: [&str; 4] = ["bash", "zsh", "fish", "powershell"];
/// The words that ask the program for the downloads.
const LIST: [&str; 2] = ["list", "--json"];
/// How long `xdl list --json` may take.
const LIMIT: Duration = Duration::from_millis(300);
/// How long the connection to the port of the engine may take; the engine is on this computer.
const PROBE: Duration = Duration::from_millis(100);

const LOAD: &str = "Print the script that makes the Tab key complete xdl in a shell.

The shell asks xdl for the words every time Tab is pressed, so load the script when the shell starts:

  bash        source <(xdl completion bash)                               in ~/.bashrc
  zsh         source <(xdl completion zsh)                                in ~/.zshrc, after compinit
  fish        xdl completion fish | source                                in ~/.config/fish/config.fish
  powershell  xdl completion powershell | Out-String | Invoke-Expression  in $PROFILE

The ids of the downloads are offered while an engine runs. Tab never starts an engine.";

/// `xdl completion <shell>`.
pub fn command() -> Command {
    Command::new("completion")
        .about("Print the script that makes the Tab key complete xdl")
        .long_about(LOAD)
        .arg(
            Arg::new("shell")
                .required(true)
                .value_name("SHELL")
                .value_parser(SHELLS)
                .help("The shell the script is for"),
        )
}

/// Writes the script for the shell that `matches` names.
pub fn run(matches: &ArgMatches, out: &mut dyn Write) -> io::Result<()> {
    let shell = matches
        .get_one::<String>("shell")
        .expect("the shell is required");
    script(shell, out)
}

/// Answers the shell when it asks and ends the program; returns when the program was started by a user.
/// It must run before the program writes anything.
pub fn hook(factory: impl Fn() -> Command) {
    CompleteEnv::with_factory(move || quiet(factory()))
        .var(VAR)
        .bin(BIN)
        .completer(BIN)
        .complete();
}

/// The tree the shell is answered from. The help flags are left out: clap_complete offers them after every
/// space, so after `pause ` Tab would show `--help` instead of the downloads, or instead of nothing.
pub fn quiet(command: Command) -> Command {
    command.disable_help_flag(true).mut_subcommands(quiet)
}

/// The ids of the downloads, with the name of the file as help; empty while no engine runs.
pub fn downloads() -> Vec<CompletionCandidate> {
    let host = Host::of(std::env::consts::OS);
    names(host, &|name| std::env::var(name).ok(), &|| {
        output_within(list(), LIMIT)
    })
}

fn script(shell: &str, out: &mut dyn Write) -> io::Result<()> {
    let completer: &dyn EnvCompleter = match shell {
        "bash" => &Bash,
        "zsh" => &Zsh,
        "fish" => &Fish,
        _ => &Powershell,
    };
    completer.write_registration(VAR, BIN, BIN, BIN, out)
}

/// `list` is asked only when `env` gives a home folder with an `engine.json` whose port answers.
/// Nothing that is run here can start an engine.
fn names(
    host: Host,
    env: &dyn Fn(&str) -> Option<String>,
    list: &dyn Fn() -> Option<String>,
) -> Vec<CompletionCandidate> {
    home(host, env)
        .and_then(|home| engine_port(&home))
        .filter(|port| answers(*port))
        .and_then(|_| list())
        .map(|page| candidates(&page))
        .unwrap_or_default()
}

/// This program, asked for the downloads.
fn list() -> Process {
    let mut process = Process::new(std::env::current_exe().unwrap_or_default());
    process.args(LIST);
    process
}

/// The system the program runs on; the folder of the engine is not the same on each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    Linux,
    Mac,
    Windows,
}

impl Host {
    /// The system by the name that `std::env::consts::OS` gives; every other system is taken as Linux.
    pub fn of(os: &str) -> Self {
        match os {
            "windows" => Self::Windows,
            "macos" => Self::Mac,
            _ => Self::Linux,
        }
    }
}

/// The home folder of the engine: `XDOWNLOADER_HOME`, else the folder of the system.
pub fn home(host: Host, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let get = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    get("XDOWNLOADER_HOME").or_else(|| system_home(host, &get))
}

fn system_home(host: Host, get: &dyn Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    match host {
        Host::Linux => {
            get("HOME").map(|home| home.join(".local").join("share").join("xdownloader"))
        }
        Host::Mac => get("HOME").map(|home| {
            home.join("Library")
                .join("Application Support")
                .join("xDownloader")
        }),
        Host::Windows => get("LOCALAPPDATA")
            .or_else(|| get("USERPROFILE").map(|profile| profile.join("AppData").join("Local")))
            .map(|folder| folder.join("xDownloader")),
    }
}

/// What the engine writes into `engine.json` that is needed here.
#[derive(Deserialize)]
struct Engine {
    port: u16,
}

fn engine_port(home: &Path) -> Option<u16> {
    std::fs::read_to_string(home.join("engine.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Engine>(&text).ok())
        .map(|engine| engine.port)
}

/// Does something answer on this port of this computer? Nothing is sent.
fn answers(port: u16) -> bool {
    TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), PROBE).is_ok()
}

/// The part of a `DownloadPage` that is needed here.
#[derive(Deserialize)]
struct Page {
    items: Vec<Item>,
}

/// A download: its id is what the commands take, the name of the file is shown beside it.
#[derive(Deserialize)]
struct Item {
    id: String,
    name: Option<String>,
}

fn candidates(page: &str) -> Vec<CompletionCandidate> {
    serde_json::from_str::<Page>(page)
        .map(|page| page.items)
        .unwrap_or_default()
        .into_iter()
        .map(|item| CompletionCandidate::new(item.id).help(item.name.map(Into::into)))
        .collect()
}

/// What the program wrote, when it ended with success within `limit`. A program that is still there
/// at the limit is stopped.
fn output_within(mut process: Process, limit: Duration) -> Option<String> {
    let mut child = process
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut text = String::new();
        let _ = sender.send(stdout.read_to_string(&mut text).ok().map(|_| text));
    });
    match receiver.recv_timeout(limit) {
        Ok(Some(text)) => child.wait().ok().filter(ExitStatus::success).map(|_| text),
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

/// A writer that always fails; the tests of this file and of `main.rs` share it.
#[cfg(test)]
pub struct Broken;

#[cfg(test)]
impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::BrokenPipe))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Arg;
    use clap_complete::engine::{ArgValueCandidates, complete};
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::net::TcpListener;
    use std::time::Instant;

    const FIRST: &str = "dl_01HZX3K9T6E2Q8W4N5B7C1D0AF";
    const SECOND: &str = "dl_01J0A5B6C7D8E9F0G1H2J3K4M5";
    const PAGE: &str = r#"{"items":[
        {"id":"dl_01HZX3K9T6E2Q8W4N5B7C1D0AF","name":"ubuntu-24.04.iso","state":"running","size":6000000000},
        {"id":"dl_01J0A5B6C7D8E9F0G1H2J3K4M5","name":"report final.pdf","state":"paused","size":null}
    ],"next":null,"total":2}"#;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect();
        move |name| map.get(name).cloned()
    }

    fn values(candidates: &[CompletionCandidate]) -> Vec<String> {
        candidates
            .iter()
            .map(|c| c.get_value().to_string_lossy().into_owned())
            .collect()
    }

    fn helps(candidates: &[CompletionCandidate]) -> Vec<Option<String>> {
        candidates
            .iter()
            .map(|c| c.get_help().map(ToString::to_string))
            .collect()
    }

    fn engine_json(home: &Path, text: &str) {
        std::fs::write(home.join("engine.json"), text).unwrap();
    }

    // The ids of the downloads, with the name of the file as help.

    #[test]
    fn test_ac1_the_ids_of_the_page_are_offered_with_the_names_as_help() {
        let found = candidates(PAGE);
        assert_eq!(values(&found), [FIRST, SECOND]);
        assert_eq!(
            helps(&found),
            [
                Some("ubuntu-24.04.iso".to_string()),
                Some("report final.pdf".to_string())
            ]
        );
    }

    #[test]
    fn test_ac1_a_download_without_a_name_is_offered_without_help() {
        let found = candidates(r#"{"items":[{"id":"dl_1"}]}"#);
        assert_eq!(values(&found), ["dl_1"]);
        assert_eq!(helps(&found), [None]);
    }

    #[test]
    fn test_ac2_what_is_not_a_page_of_downloads_offers_nothing() {
        for text in [
            "",
            "not json",
            "[]",
            "{}",
            r#"{"items":[],"next":null,"total":0}"#,
            r#"{"items":[{"name":"no id"}]}"#,
            r#"{"items":"no list"}"#,
        ] {
            assert!(candidates(text).is_empty(), "{text}");
        }
    }

    // Where the engine is.

    #[test]
    fn test_the_home_folder_of_the_engine_can_be_named_in_the_environment() {
        let given = env(&[("XDOWNLOADER_HOME", "/data/x"), ("HOME", "/home/a")]);
        for host in [Host::Linux, Host::Mac, Host::Windows] {
            assert_eq!(
                home(host, &given),
                Some(PathBuf::from("/data/x")),
                "{host:?}"
            );
        }
    }

    #[test]
    fn test_an_empty_or_missing_home_variable_falls_back_to_the_system_folder() {
        let given = env(&[("XDOWNLOADER_HOME", ""), ("HOME", "/home/a")]);
        let expected = PathBuf::from("/home/a").join(".local/share/xdownloader");
        assert_eq!(home(Host::Linux, &given), Some(expected));
        for host in [Host::Linux, Host::Mac, Host::Windows] {
            assert_eq!(home(host, &env(&[])), None, "{host:?}");
            assert_eq!(home(host, &env(&[("HOME", "")])), None, "{host:?}");
        }
    }

    #[test]
    fn test_the_system_home_folder_on_linux() {
        let given = env(&[("HOME", "/home/a"), ("LOCALAPPDATA", "C:/x")]);
        let expected = PathBuf::from("/home/a").join(".local/share/xdownloader");
        assert_eq!(home(Host::Linux, &given), Some(expected));
    }

    #[test]
    fn test_the_system_home_folder_on_macos() {
        let given = env(&[("HOME", "/Users/a"), ("LOCALAPPDATA", "C:/x")]);
        let expected = PathBuf::from("/Users/a").join("Library/Application Support/xDownloader");
        assert_eq!(home(Host::Mac, &given), Some(expected));
    }

    #[test]
    fn test_the_system_home_folder_on_windows() {
        let local = env(&[("LOCALAPPDATA", "C:/Users/a/AppData/Local"), ("HOME", "/h")]);
        let expected = PathBuf::from("C:/Users/a/AppData/Local").join("xDownloader");
        assert_eq!(home(Host::Windows, &local), Some(expected));
        let profile = env(&[("USERPROFILE", "C:/Users/a"), ("HOME", "/h")]);
        let expected = PathBuf::from("C:/Users/a")
            .join("AppData")
            .join("Local")
            .join("xDownloader");
        assert_eq!(home(Host::Windows, &profile), Some(expected));
    }

    #[test]
    fn test_the_system_is_known_by_the_name_of_its_os() {
        assert_eq!(Host::of("windows"), Host::Windows);
        assert_eq!(Host::of("macos"), Host::Mac);
        for os in ["linux", "freebsd", ""] {
            assert_eq!(Host::of(os), Host::Linux, "{os}");
        }
    }

    #[test]
    fn test_the_port_is_read_from_engine_json() {
        let dir = tempfile::tempdir().unwrap();
        engine_json(
            dir.path(),
            r#"{"port":17481,"pid":4242,"version":"0.1.0","more":true}"#,
        );
        assert_eq!(engine_port(dir.path()), Some(17481));
    }

    #[test]
    fn test_no_port_comes_from_a_missing_or_damaged_engine_json() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(engine_port(dir.path()), None);
        for text in ["", "{", "{}", r#"{"port":"17480"}"#, r#"{"port":70000}"#] {
            engine_json(dir.path(), text);
            assert_eq!(engine_port(dir.path()), None, "{text}");
        }
    }

    /// A port that nobody listens on: every system refuses a connection to port 0.
    const NOBODY: u16 = 0;

    #[test]
    fn test_a_port_answers_only_while_something_listens() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(answers(listener.local_addr().unwrap().port()));
        assert!(!answers(NOBODY));
    }

    // Running `xdl list --json` with a limit. The test program starts itself again as the program to run.

    const CHILD: &str = "XDL_TEST_CHILD";

    /// What the program does in the mode that `child` asked for; `nap` is how long "sleep" lasts.
    fn behave(mode: &str, nap: Duration) {
        match mode {
            "page" => print!("{PAGE}"),
            "fail" => {
                print!("{PAGE}");
                std::process::exit(3);
            }
            "bytes" => {
                io::stdout().write_all(&[0xff, 0xfe]).unwrap();
                io::stdout().flush().unwrap();
            }
            "flood" => (0..2048).for_each(|_| println!("{}", "x".repeat(1023))),
            _ => std::thread::sleep(nap),
        }
    }

    /// In a normal run this does nothing. `child` runs it again with CHILD set, and then it is the program.
    #[test]
    fn test_helper_the_program_that_the_runner_starts() {
        if let Ok(mode) = std::env::var(CHILD) {
            behave(&mode, Duration::from_secs(60));
        }
    }

    #[test]
    fn test_helper_the_program_can_wait() {
        behave("sleep", Duration::from_millis(1));
    }

    fn child(mode: &str) -> Process {
        let mut process = Process::new(std::env::current_exe().unwrap());
        process
            .args([
                "--exact",
                "completion::tests::test_helper_the_program_that_the_runner_starts",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, mode);
        process
    }

    #[test]
    fn test_the_output_of_a_program_that_ends_in_time_is_returned() {
        let text = output_within(child("page"), Duration::from_secs(60)).unwrap();
        assert!(text.contains(PAGE), "{text}");
    }

    #[test]
    fn test_a_program_that_fails_gives_nothing_even_when_it_wrote_something() {
        assert_eq!(output_within(child("fail"), Duration::from_secs(60)), None);
    }

    #[test]
    fn test_output_that_is_not_text_gives_nothing() {
        assert_eq!(output_within(child("bytes"), Duration::from_secs(60)), None);
    }

    #[test]
    fn test_a_program_that_is_too_slow_is_stopped_at_the_limit() {
        let begin = Instant::now();
        assert_eq!(
            output_within(child("sleep"), Duration::from_millis(500)),
            None
        );
        assert!(begin.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn test_a_program_that_is_not_there_gives_nothing() {
        let missing = Process::new(PathBuf::from("no-such-program-xdl-434"));
        assert_eq!(output_within(missing, Duration::from_secs(60)), None);
    }

    #[test]
    fn test_output_larger_than_a_pipe_does_not_stop_the_program() {
        let text = output_within(child("flood"), Duration::from_secs(60)).unwrap();
        assert!(text.len() > 2 * 1024 * 1024, "{}", text.len());
    }

    // The whole chain with the parts that touch the machine replaced.

    fn engine_on(port: u16) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        engine_json(dir.path(), &format!(r#"{{"port":{port}}}"#));
        dir
    }

    fn engine_that_answers() -> (tempfile::TempDir, TcpListener) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let dir = engine_on(listener.local_addr().unwrap().port());
        (dir, listener)
    }

    fn home_of(dir: &tempfile::TempDir) -> impl Fn(&str) -> Option<String> {
        let path = dir.path().to_string_lossy().into_owned();
        move |name| (name == "XDOWNLOADER_HOME").then(|| path.clone())
    }

    #[test]
    fn test_ac2_the_downloads_are_asked_of_xdl_list_json_for_at_most_300_ms() {
        assert_eq!(LIMIT, Duration::from_millis(300));
        let list = list();
        assert_eq!(list.get_program(), std::env::current_exe().unwrap());
        let words: Vec<_> = list.get_args().collect();
        assert_eq!(words, ["list", "--json"]);
    }

    /// A `list` that notes that it was asked.
    fn spy(asked: &Cell<bool>) -> impl Fn() -> Option<String> + '_ {
        move || {
            asked.set(true);
            Some(PAGE.to_string())
        }
    }

    #[test]
    fn test_ac1_the_page_of_xdl_list_is_turned_into_names_while_an_engine_answers() {
        let (dir, _engine) = engine_that_answers();
        let asked = Cell::new(false);
        let found = names(Host::Linux, &home_of(&dir), &spy(&asked));
        assert!(asked.get());
        assert_eq!(values(&found), [FIRST, SECOND]);
    }

    #[test]
    fn test_ac2_xdl_list_is_not_started_without_a_home_folder() {
        let asked = Cell::new(false);
        let found = names(Host::Linux, &env(&[]), &spy(&asked));
        assert!(found.is_empty());
        assert!(!asked.get());
    }

    #[test]
    fn test_ac2_xdl_list_is_not_started_without_an_engine_file() {
        let dir = tempfile::tempdir().unwrap();
        let asked = Cell::new(false);
        let found = names(Host::Linux, &home_of(&dir), &spy(&asked));
        assert!(found.is_empty());
        assert!(!asked.get());
    }

    #[test]
    fn test_ac2_xdl_list_is_not_started_for_an_engine_that_is_gone() {
        let dir = engine_on(NOBODY);
        let asked = Cell::new(false);
        let found = names(Host::Linux, &home_of(&dir), &spy(&asked));
        assert!(found.is_empty());
        assert!(!asked.get());
    }

    #[test]
    fn test_ac2_an_engine_that_gives_no_list_offers_nothing() {
        let (dir, _engine) = engine_that_answers();
        assert!(names(Host::Linux, &home_of(&dir), &|| None).is_empty());
    }

    // The script.

    fn script_of(shell: &str) -> String {
        let mut out = Vec::new();
        script(shell, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn test_ac1_each_shell_gets_its_own_script_that_calls_xdl_back() {
        let marks = [
            ("bash", "complete -o nospace"),
            ("zsh", "#compdef xdl"),
            ("fish", "complete --keep-order"),
            ("powershell", "Register-ArgumentCompleter"),
        ];
        let mut all = Vec::new();
        for (shell, mark) in marks {
            let text = script_of(shell);
            assert!(text.contains(mark), "{shell}: {text}");
            assert!(text.contains("XDL_COMPLETE"), "{shell}: {text}");
            all.push(text);
        }
        all.dedup();
        assert_eq!(all.len(), 4);
    }

    #[test]
    fn test_a_script_that_cannot_be_written_is_an_error() {
        let matches = command()
            .try_get_matches_from(["completion", "bash"])
            .unwrap();
        let error = run(&matches, &mut Broken).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        Broken.flush().unwrap();
    }

    #[test]
    fn test_ac1_the_command_prints_the_script_of_the_shell_it_is_given() {
        for shell in ["bash", "zsh", "fish", "powershell"] {
            let matches = command()
                .try_get_matches_from(["completion", shell])
                .unwrap();
            let mut out = Vec::new();
            run(&matches, &mut out).unwrap();
            assert_eq!(String::from_utf8(out).unwrap(), script_of(shell), "{shell}");
        }
    }

    #[test]
    fn test_a_shell_that_has_no_script_is_not_accepted() {
        for words in [
            &["completion"][..],
            &["completion", "nushell"],
            &["completion", "elvish"],
        ] {
            assert!(command().try_get_matches_from(words).is_err(), "{words:?}");
        }
    }

    // The words that clap_complete offers for a tree.

    fn tree(names: ArgValueCandidates) -> Command {
        Command::new("xdl")
            .subcommand(Command::new("pause").arg(Arg::new("id").add(names)))
            .subcommand(Command::new("list").arg(Arg::new("json").long("json")))
    }

    fn offered(tree: Command, words: &[&str]) -> Vec<String> {
        let words = words.iter().map(OsString::from).collect::<Vec<_>>();
        let index = words.len() - 1;
        let found = complete(&mut tree.clone(), words, index, None).unwrap();
        values(&found)
    }

    #[test]
    fn test_the_help_flags_are_offered_after_a_space_unless_the_tree_is_quiet() {
        let nothing = || ArgValueCandidates::new(Vec::new);
        let loud = offered(tree(nothing()), &["xdl", "pause", ""]);
        assert_eq!(loud, ["--help"]);
        let quiet = offered(quiet(tree(nothing())), &["xdl", "pause", ""]);
        assert!(quiet.is_empty(), "{quiet:?}");
    }

    #[test]
    fn test_a_quiet_tree_keeps_the_other_flags_and_every_command() {
        let nothing = ArgValueCandidates::new(Vec::new);
        let quiet = quiet(tree(nothing));
        assert_eq!(offered(quiet.clone(), &["xdl", "list", ""]), ["--json"]);
        assert_eq!(offered(quiet.clone(), &["xdl", "li"]), ["list"]);
        let all = offered(quiet, &["xdl", ""]);
        for command in ["pause", "list"] {
            assert!(all.contains(&command.to_string()), "{all:?}");
        }
    }
}
