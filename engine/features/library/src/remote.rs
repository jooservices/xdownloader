//! A saved connection, what the user may send for it and what makes it valid.

use axum::http::StatusCode;
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::ToSchema;
use xd_api_kit::Problem;

const PROTOCOLS: [&str; 5] = ["ftp", "ftps", "sftp", "webdav", "s3"];

/// What a connection is, without its id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub(crate) struct Fields {
    pub name: String,
    #[schema(value_type = String)]
    pub protocol: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub path: String,
    /// Reference of the password in the secure store.
    pub credential: Option<String>,
    pub bucket: Option<String>,
    pub region: Option<String>,
}

/// A saved connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub(crate) struct Remote {
    pub id: String,
    #[serde(flatten)]
    pub fields: Fields,
}

/// What the user sends to save a connection: every field.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    name: String,
    protocol: String,
    host: String,
    port: i64,
    user: String,
    path: String,
    credential: Option<String>,
    bucket: Option<String>,
    region: Option<String>,
}

/// What the user sends to change a connection: the fields that change. `null` empties
/// `credential`, `bucket` and `region`; a field that is left out stays.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Change {
    name: Option<String>,
    protocol: Option<String>,
    host: Option<String>,
    port: Option<i64>,
    user: Option<String>,
    path: Option<String>,
    #[serde(default, deserialize_with = "present")]
    credential: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    bucket: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    region: Option<Option<String>>,
}

fn present<'de, D: Deserializer<'de>>(de: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(de).map(Some)
}

pub(crate) fn invalid(field: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "remote.invalid").with("field", field)
}

fn port(number: i64) -> Result<u16, Problem> {
    u16::try_from(number)
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| invalid("port"))
}

impl Input {
    /// The fields of a new connection, when they are valid.
    pub(crate) fn fields(self) -> Result<Fields, Problem> {
        let fields = Fields {
            port: port(self.port)?,
            name: self.name,
            protocol: self.protocol,
            host: self.host,
            user: self.user,
            path: self.path,
            credential: self.credential,
            bucket: self.bucket,
            region: self.region,
        };
        validate(&fields).map(|()| fields)
    }
}

impl Change {
    /// The connection with the change made, when it is still valid.
    pub(crate) fn apply(self, mut fields: Fields) -> Result<Fields, Problem> {
        fields.name = self.name.unwrap_or(fields.name);
        fields.protocol = self.protocol.unwrap_or(fields.protocol);
        fields.host = self.host.unwrap_or(fields.host);
        fields.user = self.user.unwrap_or(fields.user);
        fields.path = self.path.unwrap_or(fields.path);
        fields.credential = self.credential.unwrap_or(fields.credential);
        fields.bucket = self.bucket.unwrap_or(fields.bucket);
        fields.region = self.region.unwrap_or(fields.region);
        if let Some(number) = self.port {
            fields.port = port(number)?;
        }
        validate(&fields).map(|()| fields)
    }
}

fn validate(fields: &Fields) -> Result<(), Problem> {
    let bad_host = |c: char| c.is_whitespace() || "/?#@\\".contains(c);
    if fields.name.trim().is_empty() {
        return Err(invalid("name"));
    }
    if !PROTOCOLS.contains(&fields.protocol.as_str()) {
        return Err(invalid("protocol"));
    }
    if fields.host.is_empty() || fields.host.contains(bad_host) {
        return Err(invalid("host"));
    }
    let bucket = fields.bucket.as_deref().unwrap_or_default();
    if fields.protocol == "s3" && bucket.is_empty() {
        return Err(invalid("bucket"));
    }
    Ok(())
}
