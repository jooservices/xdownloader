//! The command line: `xdl add`, `list`, `show`, `pause`, `resume`, `remove`, `open`, `watch`, `rename` and one
//! word for each noun of the API. It speaks the API to the engine and starts the engine when it does not run. The words that Tab completes are here too.
mod client;
mod commands;
mod completion;
mod idm;
mod output;

use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use clap::error::ContextKind;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use clap_complete::engine::ArgValueCandidates;

use client::{CliError, ensure_engine};
use commands::Job;

fn id_arg(ids: &ArgValueCandidates) -> Arg {
    Arg::new("id")
        .value_name("ID")
        .required(true)
        .add(ids.clone())
}

fn add() -> Command {
    Command::new("add")
        .about("Add a download")
        .arg(Arg::new("link").value_name("LINK").required(true))
        .arg(
            Arg::new("to")
                .long("to")
                .value_name("DIR")
                .help("The folder for the file; it must be inside an allowed folder"),
        )
        .arg(
            Arg::new("name")
                .long("name")
                .value_name("NAME")
                .help("The name for the file"),
        )
        .arg(
            Arg::new("no_questions")
                .long("no-questions")
                .action(ArgAction::SetTrue)
                .help("Skip an existing file without asking"),
        )
        .arg(
            Arg::new("paused")
                .long("paused")
                .action(ArgAction::SetTrue)
                .help("Add the download paused"),
        )
        .arg(
            Arg::new("when_done")
                .long("when-done")
                .value_name("ACTION")
                .value_parser(["quit"])
                .help("Quit the engine when this download is complete"),
        )
        .arg(
            Arg::new("connections")
                .long("connections")
                .value_name("N")
                .value_parser(value_parser!(u16).range(1..))
                .help("How many connections the download may use"),
        )
        .arg(
            Arg::new("wait")
                .long("wait")
                .action(ArgAction::SetTrue)
                .help("Show the progress and wait until the file is complete"),
        )
}

/// The commands of the nouns; the commands that ask for a download complete its id.
fn nouns(ids: &ArgValueCandidates) -> Vec<Command> {
    commands::tree()
        .into_iter()
        .map(|command| match command.get_name() {
            "show" | "open" | "rename" => command.mut_arg("id", |id| id.add(ids.clone())),
            _ => command,
        })
        .collect()
}

/// The commands. `ids` completes the id of a download.
fn command(ids: ArgValueCandidates) -> Command {
    Command::new("xdl")
        .bin_name("xdl")
        .about("The command line of xDownloader")
        .subcommand_required(true)
        .subcommand(completion::command())
        .subcommands(nouns(&ids))
        .subcommand(add())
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
                .arg(id_arg(&ids)),
        )
        .subcommand(
            Command::new("resume")
                .about("Resume a download")
                .arg(id_arg(&ids)),
        )
        .subcommand(
            Command::new("remove")
                .about("Remove a download; the file stays unless --files says otherwise")
                .arg(id_arg(&ids))
                .arg(
                    Arg::new("files")
                        .long("files")
                        .value_name("WHAT")
                        .value_parser(["trash", "delete"])
                        .help("Also move the file to the trash, or delete it"),
                ),
        )
}

fn tree() -> Command {
    command(ArgValueCandidates::new(completion::downloads))
}

/// Finds or starts the engine, then does the job.
async fn attempt(job: Job, out: &mut dyn Write, err: &mut dyn Write) -> Result<(), CliError> {
    let host = completion::Host::of(std::env::consts::OS);
    let folder = completion::home(host, &|name| std::env::var(name).ok()).ok_or_else(|| {
        CliError::NoEngine("there is no home folder: set XDOWNLOADER_HOME".into())
    })?;
    let client = ensure_engine(&folder).await?;
    commands::run(&client, job, out, err).await
}

/// Does a job of the engine; a failure is told on `err`. Returns the exit code.
fn work(name: &str, words: &ArgMatches, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let job = Job::read(name, words);
    let Err(error) = runtime.block_on(attempt(job, out, err)) else {
        return output::Exit::Done as u8;
    };
    let _ = writeln!(err, "{error}");
    output::code_of(&error)
}

/// Runs the words; returns the exit code.
fn run(args: Vec<OsString>, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let matches = match tree().try_get_matches_from(args) {
        Ok(matches) => matches,
        Err(error) => return explain(&error, out, err),
    };
    match matches.subcommand().expect("a command is required") {
        ("completion", words) => finish(completion::run(words, out), err),
        (name, words) => work(name, words, out, err),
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

/// What the user typed that is not known, and the nearest word that is, when there is one.
fn nearest(error: &clap::Error) -> Option<(String, String)> {
    let near = [
        ContextKind::SuggestedSubcommand,
        ContextKind::SuggestedArg,
        ContextKind::SuggestedValue,
    ];
    let wrong = [
        ContextKind::InvalidSubcommand,
        ContextKind::InvalidArg,
        ContextKind::InvalidValue,
    ];
    let first = |kinds: &[ContextKind]| kinds.iter().find_map(|kind| error.get(*kind));
    let wrong = first(&wrong).map_or_else(String::new, ToString::to_string);
    Some((wrong, first(&near)?.to_string()))
}

/// Help goes to stdout with code 0; a wrong use goes to stderr with code 2, and when a word is
/// near the one that was typed, it is named first: `xdl: "ad" is not known. Did you mean add?`
fn explain(error: &clap::Error, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let said = nearest(error).map_or_else(String::new, |(wrong, near)| {
        format!("xdl: \"{wrong}\" is not known. Did you mean {near}?\n\n")
    });
    let text = format!("{said}{}", error.render());
    let _ = if error.use_stderr() {
        err.write_all(text.as_bytes())
    } else {
        out.write_all(text.as_bytes())
    };
    u8::try_from(error.exit_code()).unwrap_or(2)
}

fn main() -> ExitCode {
    let (mut out, mut err) = (io::stdout(), io::stderr());
    if option_env!("CARGO_BIN_NAME") == Some("idman") {
        ExitCode::from(run_idman(
            std::env::args_os().skip(1).collect(),
            &mut out,
            &mut err,
        ))
    } else {
        completion::hook(tree);
        ExitCode::from(run(std::env::args_os().collect(), &mut out, &mut err))
    }
}

/// Translates IDM switches, then sends each resulting argument list through the xdl parser.
fn run_idman(args: Vec<OsString>, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let words: Vec<String> = args
        .iter()
        .map(|word| word.to_string_lossy().into_owned())
        .collect();
    let commands = match idm::translate(&words) {
        Ok(commands) => commands,
        Err(idm::UnknownSwitch(switch)) => {
            let _ = writeln!(err, "idman: unsupported switch {switch}");
            return 2;
        }
    };
    for command in commands {
        let args = std::iter::once(OsString::from("xdl"))
            .chain(command.into_iter().map(OsString::from))
            .collect();
        let code = run(args, out, err);
        if code != 0 {
            return code;
        }
    }
    0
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
    fn test_ac2_idman_unknown_switch_is_named_and_exits_with_2() {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_idman(
            words(&["/d", "https://a.com/x.zip", "/h"]),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 2);
        assert_eq!(String::from_utf8(out).unwrap(), "");
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "idman: unsupported switch /h\n"
        );
    }

    #[test]
    fn test_ac1_idman_without_switches_does_nothing() {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(run_idman(Vec::new(), &mut out, &mut err), 0);
        assert!(out.is_empty());
        assert!(err.is_empty());
    }

    #[test]
    fn test_a_wrong_use_is_explained_on_stderr_and_the_code_is_2() {
        for line in [
            &["xdl"][..],
            &["xdl", "nothing"],
            &["xdl", "pause"],
            &["xdl", "completion"],
            &["xdl", "add"],
            &["xdl", "resume"],
            &["xdl", "remove"],
        ] {
            let (code, out, err) = execute(line);
            assert_eq!((code, out.as_str()), (2, ""), "{line:?}");
            assert!(err.contains("Usage: xdl"), "{line:?}: {err}");
        }
    }

    #[test]
    fn test_a_value_that_is_not_allowed_is_explained_and_the_code_is_2() {
        for (line, part) in [
            (
                &["xdl", "add", "http://a/b", "--connections", "0"][..],
                "1..=65535",
            ),
            (
                &["xdl", "remove", FIRST, "--files=copy"],
                "[possible values: trash, delete]",
            ),
        ] {
            let (code, out, err) = execute(line);
            assert_eq!((code, out.as_str()), (2, ""), "{line:?}");
            assert!(err.contains(part), "{line:?}: {err}");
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
        for name in ["completion", "add", "list", "pause", "resume", "remove"] {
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
