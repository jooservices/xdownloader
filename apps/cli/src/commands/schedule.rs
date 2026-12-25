//! The words of `xdl schedule`.
#[cfg(test)]
use super::coverage::CommandInfo;
use super::table::{Noun, Op, verb};

const LIST: Op = ("GET", "/schedules");
const SET: Op = ("PUT", "/schedules/{id}");

/// The words of `xdl schedule`.
pub const NOUN: Noun = Noun {
    name: "schedule",
    about: "The times when downloads may run",
    verbs: &[
        verb!("list", "List the schedules", LIST),
        verb!("set", "Replace a schedule", SET),
    ],
};

/// The operations that `xdl schedule` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "schedule",
    operations: &[LIST, SET],
};
