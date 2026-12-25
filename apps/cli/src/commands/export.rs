//! The words of `xdl export`.
#[cfg(test)]
use super::coverage::CommandInfo;
use super::table::{Noun, Op, verb};

const CREATE: Op = ("POST", "/exports");

/// The words of `xdl export`.
pub const NOUN: Noun = Noun {
    name: "export",
    about: "Export the downloads",
    verbs: &[verb!("create", "Export the downloads", CREATE)],
};

/// The operations that `xdl export` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "export",
    operations: &[CREATE],
};
