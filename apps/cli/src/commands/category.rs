//! The words of `xdl category`.
#[cfg(test)]
use super::coverage::CommandInfo;
use super::table::{Noun, Op, verb};

const LIST: Op = ("GET", "/categories");
const CREATE: Op = ("POST", "/categories");
const CHANGE: Op = ("PATCH", "/categories/{id}");
const REMOVE: Op = ("DELETE", "/categories/{id}");
const TAGS: Op = ("GET", "/tags");
const UNTAG: Op = ("DELETE", "/tags/{name}");

/// The words of `xdl category`.
pub const NOUN: Noun = Noun {
    name: "category",
    about: "The categories and the tags of the downloads",
    verbs: &[
        verb!("list", "List the categories", LIST),
        verb!("create", "Create a category", CREATE),
        verb!("change", "Change a category", CHANGE),
        verb!("remove", "Remove a category", REMOVE),
        verb!("tags", "List the tags", TAGS),
        verb!("untag", "Remove a tag from every download", UNTAG),
    ],
};

/// The operations that `xdl category` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "category",
    operations: &[LIST, CREATE, CHANGE, REMOVE, TAGS, UNTAG],
};
