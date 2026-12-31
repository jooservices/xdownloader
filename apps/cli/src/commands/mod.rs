//! The commands: each one sends requests to the API and prints the answer. One module for each
//! noun; `downloads` holds the words of XDWL-129, `table` the commands that are one request each.
#[cfg(test)]
mod coverage;
mod downloads;
mod open;
mod rename;
mod show;
mod table;
mod watch;

mod backup;
mod category;
mod export;
mod import;
mod lane;
mod node;
mod queue;
mod schedule;
mod settings;
mod site;

use std::io::Write;

use clap::{ArgMatches, Command};

use crate::client::{CliError, Client};
use table::{Noun, Verb, Words};

/// The nouns whose verbs are one request each.
static NOUNS: [&Noun; 10] = [
    &queue::NOUN,
    &schedule::NOUN,
    &category::NOUN,
    &site::NOUN,
    &lane::NOUN,
    &node::NOUN,
    &settings::NOUN,
    &backup::NOUN,
    &export::NOUN,
    &import::NOUN,
];

/// The commands of this module for the command line, besides the words of XDWL-129.
pub fn tree() -> Vec<Command> {
    let nouns = NOUNS
        .iter()
        .filter(|noun| noun.name != "queue")
        .map(|noun| table::noun_command(noun));
    [
        show::command(),
        open::command(),
        watch::command(),
        rename::command(),
    ]
    .into_iter()
    .chain(nouns)
    .chain(std::iter::once(queue::command()))
    .collect()
}

/// What the user asked for. The two groups keep each `run` match small enough for the complexity gate.
#[derive(Debug, PartialEq, Eq)]
pub enum Job {
    Download(DownloadJob),
    Single(SingleJob),
    Noun(NounJob),
}

/// `xdl add`, `list`, `pause`, `resume`, and `remove`.
#[derive(Debug, PartialEq, Eq)]
pub enum DownloadJob {
    /// `xdl add <link> [--to DIR] [--connections N] [--wait]`
    Add {
        link: String,
        to: Option<String>,
        name: Option<String>,
        connections: Option<u16>,
        no_questions: bool,
        paused: bool,
        when_done: Option<String>,
        wait: bool,
    },
    /// `xdl list [--json]`
    List { json: bool },
    /// `xdl pause <id>` (the wish is `paused`) and `xdl resume <id>` (`running`)
    Change { id: String, wish: &'static str },
    /// `xdl remove <id> [--files=trash|delete]`
    Remove { id: String, files: Option<String> },
}

/// `xdl show`, `open`, `watch`, and `rename`.
#[derive(Debug, PartialEq, Eq)]
pub enum SingleJob {
    /// `xdl show <id> [--part PART]`
    Show { id: String, part: Option<String> },
    /// `xdl open <id> [--folder] [--accept-risk]`
    Open {
        id: String,
        folder: bool,
        accept_risk: bool,
    },
    /// `xdl watch [--kinds A,B] [--after ID]`
    Watch {
        kinds: Option<String>,
        after: Option<String>,
    },
    /// `xdl rename [--dry-run] PATTERN ID...`
    Rename {
        pattern: String,
        ids: Vec<String>,
        dry_run: bool,
    },
    /// `xdl rename --undo OPERATION`
    Undo { operation: String },
}

#[derive(Debug, PartialEq, Eq)]
pub enum NounJob {
    /// `xdl queue start` unpauses the main queue.
    StartQueue,
    /// `xdl <noun> <verb> ...`
    Verb { verb: &'static Verb, words: Words },
}

impl Job {
    /// The job that the words of the command `name` ask for; clap has checked them.
    pub fn read(name: &str, words: &ArgMatches) -> Self {
        match name {
            "add" | "list" | "pause" | "resume" | "remove" => Self::Download(download(name, words)),
            "show" | "open" | "watch" | "rename" => Self::Single(single(name, words)),
            _ => noun(name, words),
        }
    }
}

fn download(name: &str, words: &ArgMatches) -> DownloadJob {
    let text = |key: &str| words.get_one::<String>(key).cloned();
    let id = || text("id").expect("the id is required");
    match name {
        "add" => DownloadJob::Add {
            link: text("link").expect("the link is required"),
            to: text("to"),
            name: text("name"),
            connections: words.get_one::<u16>("connections").copied(),
            no_questions: words.get_flag("no_questions"),
            paused: words.get_flag("paused"),
            when_done: text("when_done"),
            wait: words.get_flag("wait"),
        },
        "list" => DownloadJob::List {
            json: words.get_flag("json"),
        },
        "pause" | "resume" => DownloadJob::Change {
            id: id(),
            wish: if name == "pause" { "paused" } else { "running" },
        },
        _ => DownloadJob::Remove {
            id: id(),
            files: text("files"),
        },
    }
}

fn single(name: &str, words: &ArgMatches) -> SingleJob {
    let text = |key: &str| words.get_one::<String>(key).cloned();
    match name {
        "show" => SingleJob::Show {
            id: text("id").expect("the id is required"),
            part: text("part"),
        },
        "open" => SingleJob::Open {
            id: text("id").expect("the id is required"),
            folder: words.get_flag("folder"),
            accept_risk: words.get_flag("accept_risk"),
        },
        "rename" => rename_job(text, words),
        _ => SingleJob::Watch {
            kinds: text("kinds"),
            after: text("after"),
        },
    }
}

fn rename_job(text: impl Fn(&str) -> Option<String>, words: &ArgMatches) -> SingleJob {
    if let Some(operation) = text("undo") {
        return SingleJob::Undo { operation };
    }
    let ids = words
        .get_many::<String>("id")
        .expect("the ids are required")
        .cloned()
        .collect();
    SingleJob::Rename {
        pattern: text("pattern").expect("the pattern is required"),
        ids,
        dry_run: words.get_flag("dry_run"),
    }
}

fn noun(name: &str, words: &ArgMatches) -> Job {
    let noun = NOUNS
        .iter()
        .find(|noun| noun.name == name)
        .expect("a noun of the tree");
    let (word, rest) = words.subcommand().expect("a verb is required");
    if noun.name == "queue" && word == "start" {
        return Job::Noun(NounJob::StartQueue);
    }
    let verb = noun
        .verbs
        .iter()
        .find(|verb| verb.name == word)
        .expect("a verb of the noun");
    Job::Noun(NounJob::Verb {
        verb,
        words: table::read(rest),
    })
}

/// Runs the command; what it prints goes to `out` (answers) and `err` (progress).
///
/// # Errors
/// What the engine refused or what went wrong on the way; see `CliError`.
pub async fn run(
    client: &Client,
    job: Job,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<(), CliError> {
    match job {
        Job::Download(job) => run_download(client, job, out, err).await,
        Job::Single(job) => run_single(client, job, out).await,
        Job::Noun(job) => run_noun(client, job, out).await,
    }
}

async fn run_download(
    client: &Client,
    job: DownloadJob,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<(), CliError> {
    match job {
        DownloadJob::Add {
            link,
            to,
            name,
            connections,
            no_questions,
            paused,
            when_done,
            wait,
        } => {
            downloads::add(
                client,
                downloads::Options {
                    link,
                    to,
                    name,
                    connections,
                    no_questions,
                    paused,
                    when_done,
                    wait,
                },
                out,
                err,
            )
            .await
        }
        DownloadJob::List { json } => downloads::list(client, json, out).await,
        DownloadJob::Change { id, wish } => downloads::change(client, &id, wish).await,
        DownloadJob::Remove { id, files } => downloads::remove(client, &id, files).await,
    }
}

async fn run_single(client: &Client, job: SingleJob, out: &mut dyn Write) -> Result<(), CliError> {
    match job {
        SingleJob::Show { id, part } => show::run(client, &id, part.as_deref(), out).await,
        SingleJob::Open {
            id,
            folder,
            accept_risk,
        } => open::run(client, &id, (folder, accept_risk)).await,
        SingleJob::Watch { kinds, after } => watch::run(client, (kinds, after), out).await,
        SingleJob::Rename {
            pattern,
            ids,
            dry_run,
        } => rename::run(client, &pattern, &ids, dry_run, out).await,
        SingleJob::Undo { operation } => rename::undo(client, &operation, out).await,
    }
}

async fn run_noun(client: &Client, job: NounJob, out: &mut dyn Write) -> Result<(), CliError> {
    match job {
        NounJob::StartQueue => queue::start(client).await,
        NounJob::Verb { verb, words } => table::run(client, verb, &words, out).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn job(line: &[&str]) -> Job {
        let mut tree = Command::new("xdl").subcommand_required(true);
        tree = tree.subcommands(tree_for_test());
        let args: Vec<OsString> = line.iter().map(OsString::from).collect();
        let matches = tree.try_get_matches_from(args).unwrap();
        let (name, words) = matches.subcommand().unwrap();
        Job::read(name, words)
    }

    /// The commands of this module and the five of XDWL-129 as far as `Job::read` needs them.
    fn tree_for_test() -> Vec<Command> {
        use clap::{Arg, ArgAction};
        let id = || Arg::new("id").required(true);
        let mut all = tree();
        all.extend([
            Command::new("add")
                .arg(Arg::new("link").required(true))
                .arg(Arg::new("to").long("to"))
                .arg(Arg::new("name").long("name"))
                .arg(
                    Arg::new("no_questions")
                        .long("no-questions")
                        .action(ArgAction::SetTrue),
                )
                .arg(Arg::new("paused").long("paused").action(ArgAction::SetTrue))
                .arg(
                    Arg::new("when_done")
                        .long("when-done")
                        .value_parser(["quit"]),
                )
                .arg(
                    Arg::new("connections")
                        .long("connections")
                        .value_parser(clap::value_parser!(u16)),
                )
                .arg(Arg::new("wait").long("wait").action(ArgAction::SetTrue)),
            Command::new("list").arg(Arg::new("json").long("json").action(ArgAction::SetTrue)),
            Command::new("pause").arg(id()),
            Command::new("resume").arg(id()),
            Command::new("remove")
                .arg(id())
                .arg(Arg::new("files").long("files")),
        ]);
        all
    }

    #[test]
    fn the_words_of_xdwl_129_are_read() {
        assert_eq!(
            job(&["xdl", "queue", "start"]),
            Job::Noun(NounJob::StartQueue)
        );
        assert_eq!(
            job(&[
                "xdl",
                "add",
                "http://a/b",
                "--to",
                "d",
                "--connections",
                "4",
                "--wait"
            ]),
            Job::Download(DownloadJob::Add {
                link: "http://a/b".into(),
                to: Some("d".into()),
                name: None,
                connections: Some(4),
                no_questions: false,
                paused: false,
                when_done: None,
                wait: true
            })
        );
        assert_eq!(
            job(&["xdl", "list", "--json"]),
            Job::Download(DownloadJob::List { json: true })
        );
        assert_eq!(
            job(&["xdl", "pause", "d1"]),
            Job::Download(DownloadJob::Change {
                id: "d1".into(),
                wish: "paused"
            })
        );
        assert_eq!(
            job(&["xdl", "resume", "d1"]),
            Job::Download(DownloadJob::Change {
                id: "d1".into(),
                wish: "running"
            })
        );
        assert_eq!(
            job(&["xdl", "remove", "d1", "--files", "trash"]),
            Job::Download(DownloadJob::Remove {
                id: "d1".into(),
                files: Some("trash".into())
            })
        );
    }

    #[test]
    fn the_single_commands_are_read() {
        assert_eq!(
            job(&["xdl", "show", "d1", "--part", "log"]),
            Job::Single(SingleJob::Show {
                id: "d1".into(),
                part: Some("log".into())
            })
        );
        assert_eq!(
            job(&["xdl", "open", "d1", "--folder"]),
            Job::Single(SingleJob::Open {
                id: "d1".into(),
                folder: true,
                accept_risk: false
            })
        );
        assert_eq!(
            job(&["xdl", "watch", "--kinds", "a", "--after", "3"]),
            Job::Single(SingleJob::Watch {
                kinds: Some("a".into()),
                after: Some("3".into())
            })
        );
        assert_eq!(
            job(&["xdl", "rename", "--dry-run", "clip-{n}", "d1", "d2"]),
            Job::Single(SingleJob::Rename {
                pattern: "clip-{n}".into(),
                ids: vec!["d1".into(), "d2".into()],
                dry_run: true
            })
        );
        assert_eq!(
            job(&["xdl", "rename", "--undo", "op_1"]),
            Job::Single(SingleJob::Undo {
                operation: "op_1".into()
            })
        );
    }

    #[test]
    fn a_noun_and_a_verb_are_read_with_their_words() {
        let line = [
            "xdl",
            "queue",
            "change",
            "q1",
            "--if-match",
            "7",
            "--set",
            "a=1",
        ];
        let words = Words {
            id: Some("q1".into()),
            set: vec!["a=1".into()],
            if_match: Some("7".into()),
            ..Words::default()
        };
        let verb = &queue::NOUN.verbs[2];
        assert_eq!(job(&line), Job::Noun(NounJob::Verb { verb, words }));
        assert_eq!(
            (verb.name, verb.method, verb.path),
            ("change", "PATCH", "/queues/{id}")
        );
    }

    #[test]
    fn every_noun_calls_the_operations_that_it_names() {
        let infos = [
            queue::INFO,
            schedule::INFO,
            category::INFO,
            site::INFO,
            lane::INFO,
            node::INFO,
            settings::INFO,
            backup::INFO,
            export::INFO,
            import::INFO,
        ];
        for (noun, info) in NOUNS.iter().zip(infos) {
            assert_eq!(noun.name, info.name);
            let calls: Vec<_> = noun
                .verbs
                .iter()
                .map(|verb| (verb.method, verb.path))
                .collect();
            assert_eq!(calls, info.operations, "{}", noun.name);
        }
    }

    #[test]
    fn a_verb_has_the_arguments_that_its_operation_needs() {
        let tree = table::noun_command(&category::NOUN);
        let untag = tree.find_subcommand("untag").unwrap();
        assert_eq!(
            untag
                .get_arguments()
                .next()
                .unwrap()
                .get_value_names()
                .unwrap()[0],
            "NAME"
        );
        let create = tree.find_subcommand("create").unwrap();
        let names: Vec<_> = create
            .get_arguments()
            .map(|a| a.get_id().as_str())
            .collect();
        assert_eq!(names, ["query", "set", "json"]);
        let list = tree.find_subcommand("list").unwrap();
        assert_eq!(list.get_arguments().count(), 1);
    }
}
