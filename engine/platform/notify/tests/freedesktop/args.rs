//! What the command line of the `freedesktop` test program asks for, in the words of the libtest harness.
//!
//! The program has its own `main` (no harness), so a runner such as nextest lists its tests with `--list`
//! and starts each of them as a process of its own with `--exact <name>`. This file has no platform code and is
//! compiled into the program and into the test target `freedesktop_args`, which tests it.

/// The names the test runner lists.
pub const NAMES: [&str; 6] = [
    "a_click_opens_the_folder_ac2",
    "a_closed_message_opens_nothing_ac2",
    "a_message_nobody_can_click_offers_no_click_ac2",
    "the_sound_is_asked_for_only_when_wanted",
    "a_refusal_of_the_system_is_blocked_ac1",
    "no_service_is_unavailable",
];

/// What the command line asks for.
#[derive(Debug, PartialEq)]
pub enum Ask {
    /// `--list`: print the names and stop; `ignored` is `--ignored`, and no test here is ignored.
    List { ignored: bool },
    /// Run this one test (`--exact name`) or, with no name, all of them.
    Run(Option<String>),
    /// `--exact` names a test that does not exist: a typo or a renamed test must fail, not pass.
    Unknown(String),
}

pub fn ask(args: &[String]) -> Ask {
    if args.iter().any(|arg| arg == "--list") {
        return Ask::List {
            ignored: args.iter().any(|arg| arg == "--ignored"),
        };
    }
    let exact = args.iter().position(|arg| arg == "--exact");
    match exact.and_then(|at| args.get(at + 1)) {
        Some(name) if NAMES.contains(&name.as_str()) => Ask::Run(Some(name.clone())),
        Some(name) => Ask::Unknown(name.clone()),
        None => Ask::Run(None),
    }
}

/// The lines of `--list --format terse`.
pub fn listing(ignored: bool) -> Vec<String> {
    if ignored {
        return Vec::new();
    }
    NAMES.iter().map(|name| format!("{name}: test")).collect()
}

/// Whether the test of this name is to run.
pub fn selected(only: &Option<String>, name: &str) -> bool {
    only.as_deref().is_none_or(|only| only == name)
}
