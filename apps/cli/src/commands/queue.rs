//! The words of `xdl queue`.
use clap::Command;
use hyper::Method;
use serde::Deserialize;
use serde_json::json;

use crate::client::{CliError, Client};

#[cfg(test)]
use super::coverage::CommandInfo;
use super::table::{Noun, Op, guarded, verb};

const LIST: Op = ("GET", "/queues");
const CREATE: Op = ("POST", "/queues");
const CHANGE: Op = ("PATCH", "/queues/{id}");
const REMOVE: Op = ("DELETE", "/queues/{id}");
const ORDER: Op = ("PUT", "/queues/{id}/order");

#[derive(Deserialize)]
struct QueueRevision {
    id: String,
    revision: u64,
}

/// The words of `xdl queue`.
pub const NOUN: Noun = Noun {
    name: "queue",
    about: "The queues: which downloads run, and in which order",
    verbs: &[
        verb!("list", "List the queues", LIST),
        verb!("create", "Create a queue", CREATE),
        guarded!("change", "Change a queue", CHANGE, None),
        verb!("remove", "Remove a queue", REMOVE),
        guarded!("order", "Set the order of a queue", ORDER, None),
    ],
};

/// The queue commands, including the main queue start action.
pub(super) fn command() -> Command {
    super::table::noun_command(&NOUN)
        .subcommand(Command::new("start").about("Start the main queue"))
}

/// Starts the main queue with the revision returned by `GET /queues`.
pub(super) async fn start(client: &Client) -> Result<(), CliError> {
    let queues: Vec<QueueRevision> = client
        .send(Method::GET, "/queues", &[], None)
        .await?
        .read()?;
    let revision = queues
        .iter()
        .find(|queue| queue.id == "main")
        .map(|queue| format!("\"{}\"", queue.revision))
        .ok_or_else(|| CliError::Api {
            status: 404,
            code: "queue.missing".into(),
        })?;
    let headers = [("If-Match", revision)];
    client
        .send(
            Method::PATCH,
            "/queues/main",
            &headers,
            Some(&json!({"paused": false})),
        )
        .await?;
    Ok(())
}

/// The operations that `xdl queue` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "queue",
    operations: &[LIST, CREATE, CHANGE, REMOVE, ORDER],
};
