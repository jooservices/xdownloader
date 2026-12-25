//! The words of `xdl import`.
#[cfg(test)]
use super::coverage::CommandInfo;
use super::table::{Noun, Op, verb};

const CREATE: Op = ("POST", "/imports");
const APPLY: Op = ("POST", "/imports/{id}/applications");

/// The words of `xdl import`.
pub const NOUN: Noun = Noun {
    name: "import",
    about: "Import downloads from a file",
    verbs: &[
        verb!(
            "create",
            "Read a file of downloads and show what it holds",
            CREATE,
        ),
        verb!("apply", "Add the downloads that an import found", APPLY),
    ],
};

/// The operations that `xdl import` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "import",
    operations: &[CREATE, APPLY],
};
