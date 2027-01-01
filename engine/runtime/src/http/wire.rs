//! The objects of the API as they are written on the wire. The approved file `api/openapi.yaml` is the truth.
use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use utoipa::openapi::schema::{ObjectBuilder, OneOfBuilder, Schema, SchemaType, Type};
use xd_core::control::{Desired, State};

fn nullable(kind: Type) -> Schema {
    let null = ObjectBuilder::new().schema_type(Type::Null);
    let value = ObjectBuilder::new().schema_type(kind);
    Schema::OneOf(OneOfBuilder::new().item(value).item(null).build())
}

pub(super) fn nullable_string() -> Schema {
    nullable(Type::String)
}

pub(super) fn nullable_int() -> Schema {
    nullable(Type::Integer)
}

pub(super) fn nullable_number() -> Schema {
    nullable(Type::Number)
}

pub(super) fn any_value() -> Schema {
    Schema::Object(
        ObjectBuilder::new()
            .schema_type(SchemaType::AnyValue)
            .build(),
    )
}

/// A field that is there, also when it is `null`: `Some(None)` is `null`, a missing field is `None`.
pub(super) fn present<'de, D, T>(de: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(de).map(Some)
}

/// What every error looks like. The kit writes it; this is its description.
#[derive(Serialize, ToSchema)]
#[schema(as = Problem)]
pub struct ProblemBody {
    #[serde(rename = "type")]
    #[schema(schema_with = any_value)]
    pub kind: &'static str,
    pub status: u16,
    pub code: String,
    pub values: BTreeMap<String, String>,
    pub request_id: String,
}

/// A name and a value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Header {
    pub name: String,
    pub value: String,
}

/// Where the finished file goes.
#[derive(Clone, Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Target {
    pub root: String,
    pub folder: String,
    #[schema(schema_with = nullable_string)]
    pub name: Option<String>,
}

/// What the user may change while it runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Plan {
    #[schema(schema_with = nullable_int)]
    pub connections: Option<u16>,
    #[schema(schema_with = nullable_int)]
    pub bytes_per_sec: Option<u64>,
    #[schema(schema_with = nullable_string)]
    pub queue: Option<String>,
    pub priority: i8,
}

/// A code and its values.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Failure {
    pub code: String,
    pub values: BTreeMap<String, String>,
}

/// A proxy, as a client sends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Proxy {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = String)]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = u16)]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = String)]
    pub pac_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = String)]
    pub credential: Option<String>,
    #[serde(default)]
    pub bypass: Vec<String>,
}

/// A checksum the file must have.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Checksum {
    pub algorithm: String,
    pub value: String,
}

/// What belongs to a download besides the link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Extras {
    #[schema(schema_with = nullable_string)]
    pub lane: Option<String>,
    pub proxy: Option<Proxy>,
    #[schema(schema_with = nullable_string)]
    pub credential: Option<String>,
    pub headers: Vec<Header>,
    pub checksum: Option<Checksum>,
    pub in_order: bool,
    pub browser_like: bool,
    #[schema(schema_with = nullable_string)]
    pub start_at: Option<String>,
    pub stop_queue_after: bool,
    #[schema(schema_with = nullable_string)]
    pub node: Option<String>,
    pub when_done: String,
}

impl Default for Extras {
    fn default() -> Self {
        Self {
            lane: None,
            proxy: None,
            credential: None,
            headers: Vec::new(),
            checksum: None,
            in_order: false,
            browser_like: true,
            start_at: None,
            stop_queue_after: false,
            node: None,
            when_done: "nothing".into(),
        }
    }
}

/// What the user wants from a video or a sound.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MediaWant {
    #[schema(schema_with = nullable_int)]
    pub height: Option<u32>,
    #[schema(schema_with = nullable_string)]
    pub codec: Option<String>,
    pub audio_only: bool,
    #[schema(schema_with = nullable_string)]
    pub audio_language: Option<String>,
    #[schema(schema_with = nullable_string)]
    pub subtitle_language: Option<String>,
    pub container: String,
    #[schema(schema_with = nullable_number)]
    pub from: Option<f64>,
    #[schema(schema_with = nullable_number)]
    pub to: Option<f64>,
    pub cover: bool,
    pub skip_sponsors: bool,
    pub whole_playlist: bool,
}

/// One download as clients see it. Fields of modules that do not exist yet have their empty value.
#[derive(Serialize, ToSchema)]
pub struct Download {
    pub id: String,
    pub name: String,
    pub site: String,
    pub url: String,
    pub target: Target,
    pub kind: &'static str,
    #[schema(value_type = String)]
    pub state: State,
    #[schema(value_type = String)]
    pub desired_state: Desired,
    pub hold: Option<Failure>,
    #[schema(schema_with = nullable_string)]
    pub paused_by: Option<String>,
    pub done: u64,
    #[schema(schema_with = nullable_int)]
    pub size: Option<u64>,
    pub plan: Plan,
    pub failure: Option<Failure>,
    pub extras: Extras,
    pub resumable: bool,
    pub insecure_tls_consent: bool,
    pub verified: String,
    pub scan: String,
    pub presence: &'static str,
    pub tags: Vec<String>,
    pub note: String,
    #[schema(schema_with = nullable_string)]
    pub page_url: Option<String>,
    #[schema(schema_with = nullable_string)]
    pub group: Option<String>,
    pub owner: String,
    pub by: String,
    pub added_at: String,
    #[schema(schema_with = nullable_string)]
    pub finished_at: Option<String>,
    pub revision: u64,
}

/// One page of the list.
#[derive(Serialize, ToSchema)]
pub struct DownloadPage {
    pub items: Vec<Download>,
    #[schema(schema_with = nullable_string)]
    pub next: Option<String>,
    pub total: u64,
}

/// A folder the user may use.
#[derive(Serialize, ToSchema)]
pub struct Root {
    pub id: String,
    pub path: String,
    pub free_bytes: u64,
    pub total_bytes: u64,
    pub writable: bool,
    pub default: bool,
}

/// What the server told about a link.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct ProbeAnswer {
    pub draft: String,
    pub kind: &'static str,
    pub name: String,
    #[schema(schema_with = nullable_int)]
    pub size: Option<u64>,
    pub resumable: bool,
    #[schema(schema_with = nullable_string)]
    pub content_type: Option<String>,
    #[schema(schema_with = nullable_string)]
    pub duplicate_of: Option<String>,
    pub exists: bool,
    pub free_bytes: u64,
}

/// Link and everything that goes with it, as a probe and a new download carry it.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProbeIn {
    pub url: String,
    #[schema(value_type = String)]
    pub method: Option<String>,
    #[schema(value_type = Vec<Header>)]
    pub headers: Option<Vec<Header>>,
    #[schema(value_type = String)]
    pub body_base64: Option<String>,
    #[schema(value_type = String)]
    pub page_url: Option<String>,
    #[schema(value_type = String)]
    pub credential: Option<String>,
}

/// A download to add.
#[derive(Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewDownload {
    #[serde(default)]
    #[schema(value_type = String)]
    pub url: Option<String>,
    #[serde(default)]
    #[schema(value_type = String)]
    pub curl: Option<String>,
    #[serde(default)]
    #[schema(value_type = bool)]
    pub insecure_tls_consent: Option<bool>,
    #[schema(value_type = String)]
    pub method: Option<String>,
    #[schema(value_type = Vec<Header>)]
    pub headers: Option<Vec<Header>>,
    #[schema(value_type = String)]
    pub body_base64: Option<String>,
    #[schema(value_type = String)]
    pub page_url: Option<String>,
    #[schema(value_type = String)]
    pub credential: Option<String>,
    #[schema(value_type = String)]
    pub draft: Option<String>,
    #[schema(value_type = Target)]
    pub target: Option<Target>,
    #[schema(value_type = String)]
    pub desired_state: Option<Desired>,
    #[schema(value_type = Plan)]
    pub plan: Option<Plan>,
    #[schema(value_type = Extras)]
    pub extras: Option<Extras>,
    #[schema(value_type = MediaWant)]
    pub media: Option<MediaWant>,
    #[schema(value_type = Vec<String>)]
    pub mirrors: Option<Vec<String>>,
    #[schema(value_type = String)]
    pub group: Option<String>,
    #[schema(value_type = String)]
    pub resolution: Option<String>,
    #[schema(value_type = String)]
    pub on_duplicate: Option<String>,
}

/// A change. A field that is missing stays as it is; `null` sets the automatic value.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DownloadChange {
    #[schema(value_type = String)]
    pub url: Option<String>,
    #[schema(value_type = Vec<Header>)]
    pub headers: Option<Vec<Header>>,
    #[schema(value_type = Target)]
    pub target: Option<Value>,
    #[schema(value_type = String)]
    pub desired_state: Option<Desired>,
    #[schema(value_type = bool)]
    pub urgent: Option<bool>,
    #[schema(value_type = Plan)]
    pub plan: Option<Value>,
    #[schema(value_type = Extras)]
    pub extras: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    #[schema(schema_with = nullable_string)]
    pub group: Option<Option<String>>,
    #[schema(value_type = Vec<String>)]
    pub tags: Option<Vec<String>>,
    #[schema(value_type = String)]
    pub note: Option<String>,
    #[schema(value_type = String)]
    pub page_url: Option<String>,
}
