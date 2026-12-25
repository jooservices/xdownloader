//! The words of `xdl lane`.
#[cfg(test)]
use super::coverage::CommandInfo;
use super::table::{Noun, Op, verb};

const LIST: Op = ("GET", "/lanes");
const CREATE: Op = ("POST", "/lanes");
const CHANGE: Op = ("PATCH", "/lanes/{id}");
const REMOVE: Op = ("DELETE", "/lanes/{id}");
const RULES: Op = ("GET", "/lane-rules");
const SET_RULES: Op = ("PUT", "/lane-rules");

/// The words of `xdl lane`.
pub const NOUN: Noun = Noun {
    name: "lane",
    about: "The lanes (ways through the network) and their rules",
    verbs: &[
        verb!("list", "List the lanes", LIST),
        verb!("create", "Create a lane", CREATE),
        verb!("change", "Change a lane", CHANGE),
        verb!("remove", "Remove a lane", REMOVE),
        verb!("rules", "List the lane rules", RULES),
        verb!("set-rules", "Replace the lane rules", SET_RULES),
    ],
};

/// The operations that `xdl lane` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "lane",
    operations: &[LIST, CREATE, CHANGE, REMOVE, RULES, SET_RULES],
};
