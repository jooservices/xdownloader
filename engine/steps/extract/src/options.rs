//! What the user chose for this step.
use serde::Deserialize;

/// What to unpack and where to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExtractOptions {
    /// The folder below the folder of the archive; `""` is a folder with the name of the archive.
    pub to: String,
    /// References to secrets that hold passwords, tried in this order. Never the passwords themselves.
    pub passwords: Vec<String>,
    /// Remove the archive and its parts when everything is unpacked.
    pub delete_after: bool,
}
