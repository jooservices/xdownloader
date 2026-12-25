//! The command line of the `freedesktop` test program: it must list, select and refuse like the libtest harness.

#[path = "freedesktop/args.rs"]
mod args;

use args::{Ask, NAMES, ask, listing, selected};

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

#[test]
fn test_list_asks_for_the_names() {
    assert_eq!(
        ask(&words(&["--list", "--format", "terse"])),
        Ask::List { ignored: false }
    );
}

#[test]
fn test_list_ignored_asks_for_the_ignored_names() {
    assert_eq!(
        ask(&words(&["--list", "--ignored"])),
        Ask::List { ignored: true }
    );
}

#[test]
fn test_exact_with_a_known_name_runs_that_one_test() {
    let args = words(&["--exact", NAMES[2], "--nocapture"]);
    assert_eq!(ask(&args), Ask::Run(Some(NAMES[2].to_owned())));
}

#[test]
fn test_exact_with_an_unknown_name_is_refused() {
    let args = words(&["--exact", "a_click_opens_the_folder_ac3"]);
    assert_eq!(
        ask(&args),
        Ask::Unknown("a_click_opens_the_folder_ac3".to_owned())
    );
}

#[test]
fn test_exact_with_no_name_after_it_runs_all() {
    assert_eq!(ask(&words(&["--nocapture", "--exact"])), Ask::Run(None));
}

#[test]
fn test_no_arguments_run_all() {
    assert_eq!(ask(&[]), Ask::Run(None));
}

#[test]
fn test_the_listing_has_one_line_per_name() {
    let lines = listing(false);
    assert_eq!(lines.len(), NAMES.len());
    assert_eq!(lines[0], format!("{}: test", NAMES[0]));
    assert!(lines.iter().all(|line| line.ends_with(": test")));
}

#[test]
fn test_the_ignored_listing_is_empty() {
    assert!(listing(true).is_empty());
}

#[test]
fn test_selected_with_no_filter_selects_every_name() {
    assert!(NAMES.iter().all(|name| selected(&None, name)));
}

#[test]
fn test_selected_with_a_filter_selects_only_that_name() {
    let only = Some(NAMES[1].to_owned());
    assert!(selected(&only, NAMES[1]));
    assert!(!selected(&only, NAMES[0]));
}

#[test]
fn test_the_names_are_those_the_program_runs() {
    let source = include_str!("freedesktop.rs");
    for name in NAMES {
        assert!(source.contains(&format!("async fn {name}(")), "{name}");
    }
}
