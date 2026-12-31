//! The capture as the API shows it.
use serde::Serialize;
use utoipa::ToSchema;

use crate::schema::text;

/// How far the engine is with a click of the browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Accepted; the engine asks the server.
    Waiting,
    /// Data is on the disk and the engine owns the download.
    Receiving,
    /// The engine does not take it; the browser goes on.
    Refused,
}

impl State {
    /// The word that the table keeps.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Receiving => "receiving",
            Self::Refused => "refused",
        }
    }

    /// The state of a word of the table.
    pub fn of(name: &str) -> Option<Self> {
        [Self::Waiting, Self::Receiving, Self::Refused]
            .into_iter()
            .find(|state| state.name() == name)
    }
}

/// One click of the browser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct Capture {
    /// `cap_` and 26 characters.
    pub id: String,
    /// How far it is.
    pub state: State,
    /// The download that the engine made of it.
    #[schema(schema_with = text)]
    pub download_id: Option<String>,
    /// Why it is refused, for example `gate.denied`; `source.human_check` on a receiving capture whose
    /// download is held until a person passes the check of the site.
    #[schema(schema_with = text)]
    pub reason: Option<String>,
}
