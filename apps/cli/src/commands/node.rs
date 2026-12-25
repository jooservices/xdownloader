//! The words of `xdl node`.
#[cfg(test)]
use super::coverage::CommandInfo;
use super::table::{Noun, Op, verb};

const LIST: Op = ("GET", "/nodes");
const CHANGE: Op = ("PATCH", "/nodes/{id}");
const REMOVE: Op = ("DELETE", "/nodes/{id}");
const MOVE: Op = ("POST", "/downloads/{id}/moves");

/// The words of `xdl node`.
pub const NOUN: Noun = Noun {
    name: "node",
    about: "The devices that download for this engine",
    verbs: &[
        verb!("list", "List the devices", LIST),
        verb!("change", "Change a device", CHANGE),
        verb!("remove", "Remove a device", REMOVE),
        verb!("move", "Move a download to another device", MOVE),
    ],
};

/// The operations that `xdl node` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "node",
    operations: &[LIST, CHANGE, REMOVE, MOVE],
};
