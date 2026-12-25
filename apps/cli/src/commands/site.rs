//! The words of `xdl site`.
#[cfg(test)]
use super::coverage::CommandInfo;
use super::table::{Noun, Op, verb};

const LIST: Op = ("GET", "/site-rules");
const CREATE: Op = ("POST", "/site-rules");
const CHANGE: Op = ("PATCH", "/site-rules/{id}");
const REMOVE: Op = ("DELETE", "/site-rules/{id}");

/// The words of `xdl site`.
pub const NOUN: Noun = Noun {
    name: "site",
    about: "The rules for a site",
    verbs: &[
        verb!("list", "List the rules for sites", LIST),
        verb!("create", "Create a rule for a site", CREATE),
        verb!("change", "Change a rule for a site", CHANGE),
        verb!("remove", "Remove a rule for a site", REMOVE),
    ],
};

/// The operations that `xdl site` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "site",
    operations: &[LIST, CREATE, CHANGE, REMOVE],
};
