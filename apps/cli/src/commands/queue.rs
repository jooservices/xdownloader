//! The words of `xdl queue`.
#[cfg(test)]
use super::coverage::CommandInfo;
use super::table::{Noun, Op, guarded, verb};

const LIST: Op = ("GET", "/queues");
const CREATE: Op = ("POST", "/queues");
const CHANGE: Op = ("PATCH", "/queues/{id}");
const REMOVE: Op = ("DELETE", "/queues/{id}");
const ORDER: Op = ("PUT", "/queues/{id}/order");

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

/// The operations that `xdl queue` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "queue",
    operations: &[LIST, CREATE, CHANGE, REMOVE, ORDER],
};
