//! The program as the shell calls it: the script it prints and what it answers when Tab is pressed.
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const SHELLS: [&str; 4] = ["bash", "zsh", "fish", "powershell"];

fn xdl() -> Command {
    Command::new(env!("CARGO_BIN_EXE_xdl"))
}

/// What the script of `shell` does when Tab is pressed: it asks the program with the words of the line.
/// The last word is the one under the cursor; it is empty after a space.
fn tab(shell: &str, home: &Path, words: &[&str]) -> Output {
    let last = (words.len() - 1).to_string();
    let mut command = xdl();
    command
        .env("XDOWNLOADER_HOME", home)
        .env("XDL_COMPLETE", shell);
    match shell {
        "bash" => command
            .env("_CLAP_IFS", "\u{b}")
            .env("_CLAP_COMPLETE_INDEX", &last)
            .env("_CLAP_COMPLETE_COMP_TYPE", "9")
            .env("_CLAP_COMPLETE_SPACE", "false"),
        "zsh" => command
            .env("_CLAP_IFS", "\n")
            .env("_CLAP_COMPLETE_INDEX", &last),
        _ => &mut command,
    };
    command.arg("--").args(words).output().unwrap()
}

/// The words the shell shows, without the help text that fish, zsh and PowerShell print after them.
fn offered(shell: &str, output: &Output) -> Vec<String> {
    let text = String::from_utf8_lossy(&output.stdout);
    let separator = if shell == "bash" { '\u{b}' } else { '\n' };
    text.split(separator)
        .filter(|line| !line.is_empty())
        .map(|line| {
            line.split(['\t', ':'])
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

fn ok(output: &Output) {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

/// A port that nobody listens on. A program that another test started a moment ago can still hold the
/// socket that was closed, so this waits until the port refuses.
fn a_port_nobody_listens_on() -> u16 {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let refused = (0..2000).any(|_| {
        std::thread::sleep(Duration::from_millis(5));
        TcpStream::connect(("127.0.0.1", port)).is_err()
    });
    assert!(refused, "the port {port} stays open");
    port
}

fn engine_json(home: &Path, port: u16) {
    let text = format!(r#"{{"port":{port},"pid":4242,"version":"0.1.0"}}"#);
    std::fs::write(home.join("engine.json"), text).unwrap();
}

fn files_in(home: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(home)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn test_ac1_every_shell_gets_a_script_for_xdl() {
    let marks = [
        ("bash", "complete -o nospace"),
        ("zsh", "#compdef xdl"),
        ("fish", "complete --keep-order --exclusive --command xdl"),
        (
            "powershell",
            "Register-ArgumentCompleter -Native -CommandName xdl",
        ),
    ];
    for (shell, mark) in marks {
        let output = xdl().args(["completion", shell]).output().unwrap();
        ok(&output);
        let script = String::from_utf8(output.stdout).unwrap();
        assert!(script.contains(mark), "{shell}: {script}");
        assert!(script.contains("XDL_COMPLETE"), "{shell}: {script}");
        assert!(
            !script.contains('\u{1b}'),
            "{shell}: no colours in a script"
        );
    }
}

#[test]
fn test_ac1_the_script_is_the_same_every_time() {
    for shell in SHELLS {
        let first = xdl().args(["completion", shell]).output().unwrap();
        let second = xdl().args(["completion", shell]).output().unwrap();
        assert_eq!(first.stdout, second.stdout, "{shell}");
    }
}

#[test]
fn test_ac1_pau_and_tab_become_pause_in_every_shell() {
    let home = tempfile::tempdir().unwrap();
    for shell in SHELLS {
        let output = tab(shell, home.path(), &["xdl", "pau"]);
        ok(&output);
        assert_eq!(offered(shell, &output), ["pause"], "{shell}");
    }
}

#[test]
fn test_ac1_tab_after_xdl_lists_the_commands_in_every_shell() {
    let home = tempfile::tempdir().unwrap();
    for shell in SHELLS {
        let output = tab(shell, home.path(), &["xdl", ""]);
        ok(&output);
        let words = offered(shell, &output);
        for command in ["completion", "list", "pause"] {
            assert!(
                words.iter().any(|word| word == command),
                "{shell}: {words:?}"
            );
        }
    }
}

#[test]
fn test_ac1_tab_after_completion_offers_the_four_shells() {
    let home = tempfile::tempdir().unwrap();
    for shell in SHELLS {
        let output = tab(shell, home.path(), &["xdl", "completion", ""]);
        ok(&output);
        assert_eq!(
            offered(shell, &output),
            ["bash", "zsh", "fish", "powershell"],
            "{shell}"
        );
    }
}

#[test]
fn test_ac2_without_an_engine_nothing_is_offered_after_pause_and_nothing_starts() {
    for shell in SHELLS {
        let home = tempfile::tempdir().unwrap();
        let output = tab(shell, home.path(), &["xdl", "pause", ""]);
        ok(&output);
        assert!(output.stdout.is_empty(), "{shell}: {output:?}");
        assert!(
            files_in(home.path()).is_empty(),
            "{shell}: an engine started"
        );
    }
}

#[test]
fn test_ac2_without_an_engine_the_fixed_words_are_still_offered() {
    let home = tempfile::tempdir().unwrap();
    for shell in SHELLS {
        let output = tab(shell, home.path(), &["xdl", "p"]);
        ok(&output);
        assert_eq!(offered(shell, &output), ["pause"], "{shell}");
    }
}

#[test]
fn test_ac2_a_left_over_engine_file_offers_nothing_and_starts_nothing() {
    for shell in SHELLS {
        let home = tempfile::tempdir().unwrap();
        engine_json(home.path(), a_port_nobody_listens_on());
        let output = tab(shell, home.path(), &["xdl", "pause", ""]);
        ok(&output);
        assert!(output.stdout.is_empty(), "{shell}: {output:?}");
        assert_eq!(files_in(home.path()), ["engine.json"], "{shell}");
    }
}

#[test]
fn test_ac2_an_engine_that_gives_no_list_offers_nothing_and_does_not_hang() {
    let engine = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = engine.local_addr().unwrap().port();
    for shell in SHELLS {
        let home = tempfile::tempdir().unwrap();
        engine_json(home.path(), port);
        let begin = Instant::now();
        let output = tab(shell, home.path(), &["xdl", "pause", ""]);
        ok(&output);
        assert!(output.stdout.is_empty(), "{shell}: {output:?}");
        assert!(begin.elapsed() < Duration::from_secs(10), "{shell}");
        assert_eq!(files_in(home.path()), ["engine.json"], "{shell}");
    }
}

#[test]
fn test_a_shell_without_a_script_is_refused_with_the_ones_there_are() {
    let output = xdl().args(["completion", "nushell"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("bash, zsh, fish, powershell"), "{text}");
}

#[test]
fn test_without_a_command_the_commands_are_named_and_the_code_is_2() {
    let output = xdl().output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("completion"), "{text}");
}
