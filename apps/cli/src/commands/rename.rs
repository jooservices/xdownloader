//! `xdl rename`: give finished files a new name from one pattern, or put the names back.
use std::io::Write;

use clap::{Arg, ArgAction, Command};
use hyper::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use super::downloads::encoded;
#[cfg(test)]
use super::{coverage::CommandInfo, table::Op};
use crate::client::{CliError, Client, new_idempotency_key};

/// `xdl rename [--dry-run] PATTERN ID...` and `xdl rename --undo OPERATION`.
pub fn command() -> Command {
    Command::new("rename")
        .about("Rename finished files with one pattern, or put the last names back")
        .arg(
            Arg::new("undo")
                .long("undo")
                .value_name("OPERATION")
                .help("Put the names of this operation back")
                .conflicts_with_all(["pattern", "id", "dry_run"]),
        )
        .arg(
            Arg::new("dry_run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help("Show the plan and change nothing"),
        )
        .arg(
            Arg::new("pattern")
                .value_name("PATTERN")
                .required_unless_present("undo")
                .help("The new name; {n} counts from 1 and the ending stays"),
        )
        .arg(
            Arg::new("id")
                .value_name("ID")
                .num_args(1..)
                .required_unless_present("undo")
                .help("The finished downloads to rename"),
        )
}

/// The body of a rename.
fn body(pattern: &str, ids: &[String], dry_run: bool) -> Value {
    json!({"action": "rename", "pattern": pattern, "dry_run": dry_run, "ids": ids})
}

#[derive(Deserialize)]
struct Step {
    from: String,
    to: String,
    conflict: bool,
}

#[derive(Deserialize)]
struct Answer {
    id: String,
    plan: Option<Vec<Step>>,
}

fn print_plan(out: &mut dyn Write, answer: &Answer) {
    if let Some(plan) = &answer.plan {
        for step in plan {
            let mark = if step.conflict { " conflict" } else { "" };
            let _ = writeln!(out, "{} -> {}{mark}", step.from, step.to);
        }
    }
    let _ = writeln!(out, "{}", answer.id);
}

/// Asks the engine to rename the downloads.
///
/// # Errors
/// What the engine refused; see `CliError`.
pub async fn run(
    client: &Client,
    pattern: &str,
    ids: &[String],
    dry_run: bool,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let key = ("idempotency-key", new_idempotency_key());
    let reply = client
        .send(
            Method::POST,
            "/operations",
            &[key],
            Some(&body(pattern, ids, dry_run)),
        )
        .await?;
    print_plan(out, &reply.read()?);
    Ok(())
}

/// Puts the names of one operation back.
///
/// # Errors
/// What the engine refused; see `CliError`.
pub async fn undo(client: &Client, operation: &str, out: &mut dyn Write) -> Result<(), CliError> {
    let path = format!("/operations/{}/reversals", encoded(operation));
    let reply = client
        .send(Method::POST, &path, &[], Some(&json!({})))
        .await?;
    print_plan(out, &reply.read()?);
    Ok(())
}

#[cfg(test)]
const OPERATIONS: Op = ("POST", "/operations");

#[cfg(test)]
const REVERSALS: Op = ("POST", "/operations/{id}/reversals");

/// The operations that `xdl rename` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "rename",
    operations: &[OPERATIONS, REVERSALS],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_names_the_pattern_and_the_preview() {
        let ids = vec!["d1".to_owned(), "d2".to_owned()];
        assert_eq!(
            body("clip-{n}", &ids, true),
            json!({"action": "rename", "pattern": "clip-{n}", "dry_run": true, "ids": ["d1", "d2"]})
        );
    }

    #[test]
    fn the_plan_is_one_line_per_file_and_then_the_operation() {
        let answer = Answer {
            id: "op_1".into(),
            plan: Some(vec![
                Step {
                    from: "a.bin".into(),
                    to: "b.bin".into(),
                    conflict: false,
                },
                Step {
                    from: "c.bin".into(),
                    to: "b.bin".into(),
                    conflict: true,
                },
            ]),
        };
        let mut out = Vec::new();
        print_plan(&mut out, &answer);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "a.bin -> b.bin\nc.bin -> b.bin conflict\nop_1\n"
        );
    }
}
