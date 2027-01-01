//! A download as one row of `core_download`: columns for what is filtered, JSON for the rest.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use rusqlite::types::Value;
use rusqlite::{Row, params_from_iter};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use xd_core::control::{Desired, Failure, Plan, Snapshot, State, Target};
use xd_core::source::{Purpose, Request};
use xd_store_kit::StoreError;

/// The columns of `core_download`, in the order of [`Raw::read`] and [`Raw::values`].
pub(super) const COLUMNS: &str = "id, owner, by_whom, group_id, name, site, target_json, \
    request_json, desired, state, hold, paused_by, done, size, queue, priority, plan_json, \
    failure_json, revision, added_at";

const STATES: [(State, &str); 6] = [
    (State::Held, "held"),
    (State::Queued, "queued"),
    (State::Running, "running"),
    (State::Paused, "paused"),
    (State::Completed, "completed"),
    (State::Failed, "failed"),
];

const DESIRED: [(Desired, &str); 2] = [(Desired::Running, "running"), (Desired::Paused, "paused")];

/// The text of a state in the column `state`.
pub(super) fn state_text(state: State) -> &'static str {
    name_of(&STATES, state)
}

/// The state for a text stored in the column `state`.
pub(super) fn state_of(text: &str) -> Result<State, StoreError> {
    value_of(&STATES, text)
}

/// The SQL that turns the column `state` into its place in the order of [`State`].
pub(super) fn state_rank() -> String {
    let arms: String = STATES
        .iter()
        .enumerate()
        .map(|(rank, (_, text))| format!(" WHEN '{text}' THEN {rank}"))
        .collect();
    format!("CASE state{arms} END")
}

fn name_of<T: Copy + PartialEq>(table: &[(T, &'static str)], value: T) -> &'static str {
    table
        .iter()
        .find(|(known, _)| *known == value)
        .map_or("", |(_, text)| text)
}

fn value_of<T: Copy>(table: &[(T, &str)], text: &str) -> Result<T, StoreError> {
    table
        .iter()
        .find(|(_, known)| *known == text)
        .map(|(value, _)| *value)
        .ok_or_else(|| StoreError::Damaged(format!("unknown value {text}")))
}

pub(super) fn damaged(error: impl std::fmt::Display) -> StoreError {
    StoreError::Damaged(error.to_string())
}

/// The JSON of a value. Writing these types cannot fail: their keys are text. Were it to happen,
/// the empty text is stored and reading the row reports `store.damaged`.
fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<T, StoreError> {
    serde_json::from_str(text).map_err(damaged)
}

fn number(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn unsigned(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

/// `Request` as JSON: the body in base64, the origin of the address as a flag.
#[derive(Serialize, Deserialize)]
struct RequestRow {
    link: String,
    method: String,
    page: Option<String>,
    headers: Vec<(String, String)>,
    body: Option<String>,
    credential: Option<String>,
    from_page: bool,
    options: BTreeMap<String, serde_json::Value>,
}

impl RequestRow {
    fn of(request: &Request) -> Self {
        Self {
            link: request.link.clone(),
            method: request.method.clone(),
            page: request.page.clone(),
            headers: request.headers.clone(),
            body: request.body.as_ref().map(|body| STANDARD.encode(body)),
            credential: request.credential.clone(),
            from_page: request.purpose == Purpose::Page,
            options: request.options.clone(),
        }
    }

    fn into_request(self) -> Result<Request, StoreError> {
        let body = self
            .body
            .map(|text| STANDARD.decode(text).map(Bytes::from).map_err(damaged))
            .transpose()?;
        let purpose = if self.from_page {
            Purpose::Page
        } else {
            Purpose::User
        };
        Ok(Request {
            link: self.link,
            method: self.method,
            page: self.page,
            headers: self.headers,
            body,
            credential: self.credential,
            purpose,
            options: self.options,
        })
    }
}

/// The values of one row, as the database holds them.
pub(super) struct Raw {
    id: String,
    owner: String,
    by_whom: String,
    group_id: Option<String>,
    name: String,
    site: String,
    target_json: String,
    request_json: String,
    desired: String,
    state: String,
    hold: Option<String>,
    paused_by: Option<String>,
    done: i64,
    size: Option<i64>,
    queue: Option<String>,
    priority: i64,
    plan_json: String,
    failure_json: Option<String>,
    revision: i64,
    added_at: i64,
}

impl Raw {
    pub(super) fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            owner: row.get(1)?,
            by_whom: row.get(2)?,
            group_id: row.get(3)?,
            name: row.get(4)?,
            site: row.get(5)?,
            target_json: row.get(6)?,
            request_json: row.get(7)?,
            desired: row.get(8)?,
            state: row.get(9)?,
            hold: row.get(10)?,
            paused_by: row.get(11)?,
            done: row.get(12)?,
            size: row.get(13)?,
            queue: row.get(14)?,
            priority: row.get(15)?,
            plan_json: row.get(16)?,
            failure_json: row.get(17)?,
            revision: row.get(18)?,
            added_at: row.get(19)?,
        })
    }

    pub(super) fn of(s: &Snapshot) -> Self {
        Self {
            id: s.id.clone(),
            owner: s.owner.clone(),
            by_whom: s.by.clone(),
            group_id: s.group.clone(),
            name: s.name.clone(),
            site: s.request.site().to_owned(),
            target_json: json(&s.target),
            request_json: json(&RequestRow::of(&s.request)),
            desired: name_of(&DESIRED, s.desired).to_owned(),
            state: state_text(s.state).to_owned(),
            hold: s.hold.as_ref().map(json),
            paused_by: s.paused_by.clone(),
            done: number(s.done),
            size: s.size.map(number),
            queue: s.plan.queue.clone(),
            priority: i64::from(s.plan.priority),
            plan_json: json(&s.plan),
            failure_json: s.failure.as_ref().map(json),
            revision: number(s.revision),
            added_at: s.added_at,
        }
    }

    /// The values in the order of [`COLUMNS`] followed by `normal_link` and `finished_at`, ready to bind.
    pub(super) fn values(
        self,
        normal_link: String,
        finished_at: Option<i64>,
    ) -> impl rusqlite::Params {
        let text = |value: String| Value::Text(value);
        let maybe = |value: Option<String>| value.map_or(Value::Null, Value::Text);
        params_from_iter([
            text(self.id),
            text(self.owner),
            text(self.by_whom),
            maybe(self.group_id),
            text(self.name),
            text(self.site),
            text(self.target_json),
            text(self.request_json),
            text(self.desired),
            text(self.state),
            maybe(self.hold),
            maybe(self.paused_by),
            Value::Integer(self.done),
            self.size.map_or(Value::Null, Value::Integer),
            maybe(self.queue),
            Value::Integer(self.priority),
            text(self.plan_json),
            maybe(self.failure_json),
            Value::Integer(self.revision),
            Value::Integer(self.added_at),
            text(normal_link),
            finished_at.map_or(Value::Null, Value::Integer),
        ])
    }

    pub(super) fn into_snapshot(self) -> Result<Snapshot, StoreError> {
        let hold: Option<Failure> = self.hold.as_deref().map(parse).transpose()?;
        let failure: Option<Failure> = self.failure_json.as_deref().map(parse).transpose()?;
        let plan: Plan = parse(&self.plan_json)?;
        Ok(Snapshot {
            id: self.id,
            name: self.name,
            target: parse::<Target>(&self.target_json)?,
            request: parse::<RequestRow>(&self.request_json)?.into_request()?,
            desired: value_of(&DESIRED, &self.desired)?,
            state: value_of(&STATES, &self.state)?,
            hold,
            paused_by: self.paused_by,
            done: unsigned(self.done),
            size: self.size.map(unsigned),
            owner: self.owner,
            by: self.by_whom,
            group: self.group_id,
            plan,
            failure,
            added_at: self.added_at,
            revision: unsigned(self.revision),
        })
    }
}

/// The request as JSON, as stored in `core_download.request_json`.
pub(super) fn request_text(request: &Request) -> String {
    json(&RequestRow::of(request))
}

/// The mark as JSON, and back.
pub(super) fn mark_text(mark: &xd_core::resume::Mark) -> String {
    json(mark)
}

pub(super) fn mark_of(text: &str) -> Result<xd_core::resume::Mark, StoreError> {
    parse(text)
}
