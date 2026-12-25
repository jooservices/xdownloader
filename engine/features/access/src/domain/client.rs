//! A key for a program or a device: what it is, its form, and how it is made.

use axum::http::Method;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use xd_api_kit::{Role, Via};

/// What a key is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The browser extension.
    Extension,
    /// The command line.
    Cli,
    /// An app.
    App,
    /// An AI client.
    Mcp,
}

/// What a key may do besides its role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Everything the role allows.
    All,
    /// Only adding.
    AddOnly,
    /// Only reading.
    ReadOnly,
}

/// The role of a key, as the API writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RoleName {
    /// Settings, users, everything.
    Admin,
    /// Read, add and change own downloads.
    Member,
    /// Read.
    Viewer,
}

impl Kind {
    /// The way a request with a key of this kind came in.
    #[must_use]
    pub const fn via(self) -> Via {
        match self {
            Self::Extension => Via::Extension,
            Self::Cli => Via::Cli,
            Self::App => Via::Api,
            Self::Mcp => Via::Mcp,
        }
    }

    /// The text that the table keeps.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::Extension => "extension",
            Self::Cli => "cli",
            Self::App => "app",
            Self::Mcp => "mcp",
        }
    }

    /// The kind that a stored text names; an unknown one is the weakest way in, an app.
    #[must_use]
    pub fn read(text: &str) -> Self {
        match text {
            "extension" => Self::Extension,
            "cli" => Self::Cli,
            "mcp" => Self::Mcp,
            _ => Self::App,
        }
    }
}

impl Scope {
    /// The text that the table keeps.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::AddOnly => "add_only",
            Self::ReadOnly => "read_only",
        }
    }

    /// The scope that a stored text names; an unknown one is the narrowest, read only.
    #[must_use]
    pub fn read(text: &str) -> Self {
        match text {
            "all" => Self::All,
            "add_only" => Self::AddOnly,
            _ => Self::ReadOnly,
        }
    }
}

/// The routes that add a download: the download itself and its probe.
const ADDING: [&str; 2] = ["/api/v1/downloads", "/api/v1/probes"];

impl Scope {
    /// May a key of this scope send this request? Read only is GET and HEAD; add only is that and
    /// the POST that adds a download or probes a link; all is everything the role allows.
    #[must_use]
    pub fn allows(self, method: &Method, path: &str) -> bool {
        let reads = matches!(*method, Method::GET | Method::HEAD);
        match self {
            Self::All => true,
            Self::ReadOnly => reads,
            Self::AddOnly => reads || (*method == Method::POST && ADDING.contains(&path)),
        }
    }
}

impl RoleName {
    /// The text that the table keeps.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Member => "member",
            Self::Viewer => "viewer",
        }
    }

    /// The role of the actor.
    #[must_use]
    pub const fn role(self) -> Role {
        match self {
            Self::Admin => Role::Admin,
            Self::Member => Role::Member,
            Self::Viewer => Role::Viewer,
        }
    }

    /// The role that a stored text names; an unknown one is the weakest.
    #[must_use]
    pub fn read(text: &str) -> Self {
        match text {
            "admin" => Self::Admin,
            "member" => Self::Member,
            _ => Self::Viewer,
        }
    }
}

/// What every key starts with.
const PREFIX: &str = "xdl_";
/// The characters after the prefix.
const LENGTH: usize = 43;
/// 64 characters: a random byte, cut to 6 bits, picks one without a bias.
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
/// The alphabet of an id, as the ids of downloads have it.
const ID_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    bytes
}

/// A new key: `xdl_` and 43 random characters, about 258 bits.
#[must_use]
pub fn new_key() -> String {
    let body: String = random::<LENGTH>()
        .iter()
        .map(|byte| char::from(ALPHABET[usize::from(byte & 63)]))
        .collect();
    format!("{PREFIX}{body}")
}

/// A new id: `cl_` and 26 random characters.
#[must_use]
pub fn new_id() -> String {
    let body: String = random::<26>()
        .iter()
        .map(|byte| char::from(ID_ALPHABET[usize::from(byte & 31)]))
        .collect();
    format!("cl_{body}")
}

/// Has the text the form of a key? A text that has not is refused before the table is asked.
#[must_use]
pub fn is_key(text: &str) -> bool {
    text.strip_prefix(PREFIX).is_some_and(|body| {
        body.len() == LENGTH && body.bytes().all(|byte| ALPHABET.contains(&byte))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_xdl_and_43_characters_and_is_new_every_time() {
        let (a, b) = (new_key(), new_key());
        assert_eq!(a.len(), 47);
        assert!(is_key(&a) && is_key(&b));
        assert_ne!(a, b);
    }

    #[test]
    fn a_text_of_another_form_is_no_key() {
        let key = new_key();
        assert!(!is_key(""));
        assert!(!is_key(&key[1..]));
        assert!(!is_key(&format!("{key}a")));
        assert!(!is_key(&key.replace("xdl_", "xdk_")));
        assert!(!is_key(&format!("xdl_{}", "!".repeat(43))));
    }

    #[test]
    fn an_id_is_cl_and_26_characters() {
        let id = new_id();
        assert!(id.starts_with("cl_"));
        assert_eq!(id.len(), 29);
        assert_ne!(id, new_id());
    }

    #[test]
    fn stored_kinds_are_read_and_an_unknown_one_is_an_app() {
        for kind in [Kind::Extension, Kind::Cli, Kind::App, Kind::Mcp] {
            assert_eq!(Kind::read(kind.text()), kind);
        }
        assert_eq!(Kind::read("x"), Kind::App);
    }

    #[test]
    fn stored_scopes_are_read_and_an_unknown_one_is_the_narrowest() {
        for scope in [Scope::All, Scope::AddOnly, Scope::ReadOnly] {
            assert_eq!(Scope::read(scope.text()), scope);
        }
        assert_eq!(Scope::read("x"), Scope::ReadOnly);
    }

    #[test]
    fn stored_roles_are_read_and_an_unknown_one_is_the_weakest() {
        for role in [RoleName::Admin, RoleName::Member, RoleName::Viewer] {
            assert_eq!(RoleName::read(role.text()), role);
        }
        assert_eq!(RoleName::read("x"), RoleName::Viewer);
        assert_eq!(RoleName::Admin.role(), Role::Admin);
        assert_eq!(RoleName::Member.role(), Role::Member);
        assert_eq!(RoleName::Viewer.role(), Role::Viewer);
    }

    const DOWNLOADS: &str = "/api/v1/downloads";

    #[test]
    fn read_only_allows_get_and_head() {
        assert!(Scope::ReadOnly.allows(&Method::GET, DOWNLOADS));
        assert!(Scope::ReadOnly.allows(&Method::HEAD, DOWNLOADS));
        assert!(!Scope::ReadOnly.allows(&Method::POST, DOWNLOADS));
    }

    #[test]
    fn add_only_allows_reading_and_the_post_that_adds() {
        assert!(Scope::AddOnly.allows(&Method::GET, "/api/v1/clients"));
        assert!(Scope::AddOnly.allows(&Method::POST, DOWNLOADS));
        assert!(Scope::AddOnly.allows(&Method::POST, "/api/v1/probes"));
        assert!(!Scope::AddOnly.allows(&Method::POST, "/api/v1/downloads/dl_1/moves"));
        assert!(!Scope::AddOnly.allows(&Method::PUT, DOWNLOADS));
        assert!(!Scope::AddOnly.allows(&Method::DELETE, "/api/v1/downloads/dl_1"));
    }

    #[test]
    fn all_allows_everything() {
        assert!(Scope::All.allows(&Method::DELETE, "/api/v1/downloads/dl_1"));
    }

    #[test]
    fn a_kind_names_the_way_in() {
        assert_eq!(Kind::Extension.via(), Via::Extension);
        assert_eq!(Kind::Cli.via(), Via::Cli);
        assert_eq!(Kind::App.via(), Via::Api);
        assert_eq!(Kind::Mcp.via(), Via::Mcp);
    }
}
