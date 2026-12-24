//! The command line.
//!
//! The words that Tab completes are here; the commands themselves are built by their own tickets.
mod completion;

use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use clap::{Arg, ArgAction, Command};
use clap_complete::engine::ArgValueCandidates;

/// The commands. `ids` completes the id of a download.
fn command(ids: ArgValueCandidates) -> Command {
    Command::new("xdl")
        .bin_name("xdl")
        .about("The command line of xDownloader")
        .subcommand_required(true)
        .subcommand(completion::command())
        .subcommand(
            Command::new("list").about("List the downloads").arg(
                Arg::new("json")
                    .long("json")
                    .action(ArgAction::SetTrue)
                    .help("Print one JSON document"),
            ),
        )
        .subcommand(
            Command::new("pause")
                .about("Pause a download")
                .arg(Arg::new("id").value_name("ID").required(true).add(ids)),
        )
}

fn tree() -> Command {
    command(ArgValueCandidates::new(completion::downloads))
}

/// Runs the words; returns the exit code.
fn run(args: Vec<OsString>, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let matches = match tree().try_get_matches_from(args) {
        Ok(matches) => matches,
        Err(error) => return explain(&error, out, err),
    };
    match matches.subcommand().expect("a command is required") {
        ("completion", matches) => finish(completion::run(matches, out), err),
        (name, _) => {
            let _ = writeln!(err, "xdl {name} is not built yet");
            1
        }
    }
}

fn finish(result: io::Result<()>, err: &mut dyn Write) -> u8 {
    match result {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(err, "xdl: {error}");
            1
        }
    }
}

/// Help goes to stdout with code 0; a wrong use goes to stderr with code 2.
fn explain(error: &clap::Error, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let text = error.render().to_string();
    let _ = if error.use_stderr() {
        err.write_all(text.as_bytes())
    } else {
        out.write_all(text.as_bytes())
    };
    u8::try_from(error.exit_code()).unwrap_or(2)
}

fn main() -> ExitCode {
    completion::hook(tree);
    ExitCode::from(run(
        std::env::args_os().collect(),
        &mut io::stdout(),
        &mut io::stderr(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap_complete::engine::{CompletionCandidate, complete};
    use clap_complete::env::{EnvCompleter, Fish, Powershell};

    const FIRST: &str = "dl_01HZX3K9T6E2Q8W4N5B7C1D0AF";
    const SECOND: &str = "dl_01J0A5B6C7D8E9F0G1H2J3K4M5";

    fn two_downloads() -> Vec<CompletionCandidate> {
        vec![
            CompletionCandidate::new(FIRST).help(Some("ubuntu-24.04.iso".into())),
            CompletionCandidate::new(SECOND).help(Some("report final.pdf".into())),
        ]
    }

    /// The tree the way the shell sees it, with `found` as the downloads there are.
    fn tree(found: fn() -> Vec<CompletionCandidate>) -> Command {
        completion::quiet(command(ArgValueCandidates::new(found)))
    }

    fn words(line: &[&str]) -> Vec<OsString> {
        line.iter().map(OsString::from).collect()
    }

    fn offered(found: fn() -> Vec<CompletionCandidate>, line: &[&str]) -> Vec<String> {
        let index = line.len() - 1;
        let offers = complete(&mut tree(found), words(line), index, None).unwrap();
        offers
            .iter()
            .map(|c| c.get_value().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn test_ac1_pau_and_tab_become_pause() {
        assert_eq!(offered(two_downloads, &["xdl", "pau"]), ["pause"]);
        assert_eq!(offered(Vec::new, &["xdl", "pau"]), ["pause"]);
    }

    #[test]
    fn test_ac1_after_pause_the_next_tab_offers_the_downloads() {
        assert_eq!(
            offered(two_downloads, &["xdl", "pause", ""]),
            [FIRST, SECOND]
        );
        assert_eq!(
            offered(two_downloads, &["xdl", "pause", "dl_01J"]),
            [SECOND]
        );
        assert!(offered(two_downloads, &["xdl", "pause", "x"]).is_empty());
    }

    #[test]
    fn test_ac2_after_pause_nothing_is_offered_when_there_are_no_downloads() {
        assert!(offered(Vec::new, &["xdl", "pause", ""]).is_empty());
    }

    #[test]
    fn test_ac1_after_completion_the_four_shells_are_offered() {
        assert_eq!(
            offered(Vec::new, &["xdl", "completion", ""]),
            ["bash", "zsh", "fish", "powershell"]
        );
    }

    /// What the program prints for the shell, for the shells that need nothing from the environment.
    fn printed(shell: &dyn EnvCompleter, line: &[&str]) -> String {
        let mut out = Vec::new();
        let mut tree = tree(two_downloads);
        shell
            .write_complete(&mut tree, words(line), None, &mut out)
            .unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn test_ac1_fish_and_powershell_show_the_file_name_after_the_id() {
        let expected = format!("{FIRST}\tubuntu-24.04.iso\n{SECOND}\treport final.pdf\n");
        assert_eq!(printed(&Fish, &["xdl", "pause", ""]), expected);
        assert_eq!(printed(&Powershell, &["xdl", "pause", ""]), expected);
        assert_eq!(printed(&Fish, &["xdl", "pau"]), "pause\tPause a download\n");
    }

    fn execute(line: &[&str]) -> (u8, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let args = words(line);
        let code = run(args, &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    #[test]
    fn test_ac1_xdl_completion_prints_the_script() {
        let (code, out, err) = execute(&["xdl", "completion", "bash"]);
        assert_eq!((code, err.as_str()), (0, ""));
        assert!(out.contains("complete -o nospace"), "{out}");
    }

    #[test]
    fn test_a_script_that_cannot_be_written_is_told_and_the_code_is_1() {
        let mut err = Vec::new();
        let args = words(&["xdl", "completion", "bash"]);
        assert_eq!(run(args, &mut completion::Broken, &mut err), 1);
        assert_eq!(String::from_utf8(err).unwrap(), "xdl: broken pipe\n");
    }

    #[test]
    fn test_the_commands_that_are_not_built_yet_say_so_and_the_code_is_1() {
        for line in [
            &["xdl", "list"][..],
            &["xdl", "list", "--json"],
            &["xdl", "pause", FIRST],
        ] {
            let (code, out, err) = execute(line);
            assert_eq!((code, out.as_str()), (1, ""), "{line:?}");
            assert!(err.contains("not built yet"), "{line:?}: {err}");
        }
    }

    #[test]
    fn test_a_wrong_use_is_explained_on_stderr_and_the_code_is_2() {
        for line in [
            &["xdl"][..],
            &["xdl", "nothing"],
            &["xdl", "pause"],
            &["xdl", "completion"],
        ] {
            let (code, out, err) = execute(line);
            assert_eq!((code, out.as_str()), (2, ""), "{line:?}");
            assert!(err.contains("Usage: xdl"), "{line:?}: {err}");
        }
    }

    #[test]
    fn test_a_shell_without_a_script_is_refused_with_the_ones_there_are() {
        let (code, out, err) = execute(&["xdl", "completion", "nushell"]);
        assert_eq!((code, out.as_str()), (2, ""));
        assert!(
            err.contains("[possible values: bash, zsh, fish, powershell]"),
            "{err}"
        );
    }

    #[test]
    fn test_help_is_printed_on_stdout_and_the_code_is_0() {
        let (code, out, err) = execute(&["xdl", "--help"]);
        assert_eq!((code, err.as_str()), (0, ""));
        for name in ["completion", "list", "pause"] {
            assert!(out.contains(name), "{out}");
        }
    }

    #[test]
    fn test_ac1_the_help_of_completion_tells_how_to_load_the_script() {
        let (code, out, _) = execute(&["xdl", "completion", "--help"]);
        assert_eq!(code, 0);
        for line in [
            "source <(xdl completion bash)",
            "source <(xdl completion zsh)",
            "xdl completion fish | source",
            "xdl completion powershell | Out-String | Invoke-Expression",
        ] {
            assert!(out.contains(line), "{line}: {out}");
        }
    }
}
