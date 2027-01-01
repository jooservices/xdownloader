//! `/operations`: one action on many downloads, with the result of each item, and its undo.
//!
//! The answer of an operation is kept in the table `core_operation` (made with the tables of the
//! core, see `store`) for one hour. What is needed
//! to undo it is kept in memory for 8 seconds after the end: an undo that comes later, or after a
//! restart of the engine, is 409 `operation.final`.
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::{Extension, Json};
use bytes::Bytes;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;
use utoipa::ToSchema;
use xd_api_kit::{ApiState, Problem};
use xd_core::admission;
use xd_core::control::{
    ControlError, Desired, Downloads, New, Patch, Plan, Query, Snapshot, Target as Place,
};
use xd_core::files::Removal;

use super::convert::core_target;
use super::filter::matching;
use super::problem::control;
use super::support::keyed;
use super::time::rfc3339;
use super::wire::{NewDownload, ProblemBody, Target, nullable_string};
use super::{App, PREFIX};

#[path = "rename_action.rs"]
mod rename_action;

/// How long after the end an operation can be undone.
pub(super) const UNDO_LIFE: Duration = Duration::from_secs(8);
/// How long the answer of an operation can be read.
const KEEP: Duration = Duration::from_secs(60 * 60);

/// What happens to the files of a removed download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// They stay on the disk.
    Files,
    /// They go to the recycle bin.
    Trash,
    /// They are deleted for good.
    Delete,
}

/// What is done to every item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// The wish becomes paused.
    Pause,
    /// The wish becomes running.
    Resume,
    /// The download leaves the list.
    Remove(Keep),
    /// The download goes to this queue.
    Move(String),
    /// The finished file goes to this folder, with this name when one is given.
    MoveFiles(Place),
    /// New downloads are stored.
    Add,
}

/// Which items.
#[derive(Clone, Debug)]
pub enum OperationTarget {
    /// These downloads.
    Ids(Vec<String>),
    /// Every download that this filter finds, for example `state:failed`.
    Filter(String),
    /// New downloads, for [`Action::Add`].
    Links(Vec<New>),
}

/// An operation to run.
#[derive(Clone, Debug)]
pub struct OperationInput {
    /// What to do.
    pub action: Action,
    /// With which items.
    pub target: OperationTarget,
}

/// Where an operation stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Items are still worked on.
    Running,
    /// Every item has its result.
    Done,
}

/// The result of one item.
#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
pub struct Outcome {
    /// The download; for a new link that failed `#` and its place in the list.
    pub id: String,
    /// The item is done.
    pub ok: bool,
    /// Why it is not.
    #[schema(schema_with = nullable_problem)]
    pub problem: Option<Value>,
}

/// What a rename would do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct Step {
    /// Old name.
    pub from: String,
    /// New name.
    pub to: String,
    /// The new name is taken.
    pub conflict: bool,
}

/// One operation and the result of each item.
#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
pub struct Operation {
    /// Id of the operation.
    pub id: String,
    /// Where it stands.
    pub state: Phase,
    /// How many items it has.
    pub total: u64,
    /// One result for each item.
    pub results: Vec<Outcome>,
    /// Time until it can be undone; `null` when it cannot.
    #[schema(schema_with = nullable_string)]
    pub undo_until: Option<String>,
    /// The new names of a rename.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<Vec<Step>>,
}

fn nullable_problem() -> utoipa::openapi::schema::Schema {
    use utoipa::PartialSchema;
    use utoipa::openapi::schema::{ObjectBuilder, OneOfBuilder, Schema, Type};
    let null = ObjectBuilder::new().schema_type(Type::Null);
    Schema::OneOf(
        OneOfBuilder::new()
            .item(Problem::schema())
            .item(null)
            .build(),
    )
}

/// How to take one change back.
#[derive(Clone, Debug)]
enum Undo {
    /// Set the old wish again.
    Wish(String, Desired),
    /// Set the old choices again.
    Plan(String, Plan),
    /// Store the removed download again.
    Restore(Box<New>),
    /// Remove the new download; its files stay.
    Added(String),
    /// Put a finished file's name back.
    Rename(rename_action::Restore),
    /// Put a moved file back where it was.
    Place(String, Place),
}

/// What is needed to undo an operation, and until when.
#[derive(Clone, Debug)]
pub(super) struct Undone {
    until: i64,
    items: Vec<Undo>,
}

/// An operation that has ended and what undoes it.
struct Ended {
    operation: Operation,
    undo: Option<Undone>,
}

/// Wall time of this process that follows the clock of the runtime, so a paused clock of a test is
/// followed too.
pub(super) fn now_ms() -> i64 {
    static START: LazyLock<(i64, Instant)> = LazyLock::new(|| {
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(0));
        (wall, Instant::now())
    });
    let passed = i64::try_from(START.1.elapsed().as_millis()).unwrap_or(0);
    START.0 + passed
}

/// The prefix and 26 characters.
pub(super) fn new_id(prefix: &str) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut random = [0_u8; 26];
    getrandom::fill(&mut random).expect("the system gives random bytes");
    let letters: String = random
        .iter()
        .map(|byte| char::from(ALPHABET[usize::from(byte & 31)]))
        .collect();
    format!("{prefix}{letters}")
}

fn problem_json(problem: &Problem, request_id: &str) -> Value {
    json!({
        "type": "about:blank",
        "status": problem.status.as_u16(),
        "code": problem.code,
        "values": problem.values,
        "request_id": request_id,
    })
}

/// One item of an operation.
enum Work {
    Id(String),
    Link(Box<New>),
}

/// The files of a download as the core wants them.
const fn files_of(keep: Keep) -> Option<Removal> {
    match keep {
        Keep::Files => None,
        Keep::Trash => Some(Removal::Trash),
        Keep::Delete => Some(Removal::Delete),
    }
}

/// The wrong action for an item.
fn mismatch() -> Problem {
    invalid("target")
}

/// What stores a removed download again.
fn restore(snapshot: Snapshot) -> Undo {
    Undo::Restore(Box::new(New {
        request: snapshot.request,
        target: snapshot.target,
        desired: snapshot.desired,
        owner: snapshot.owner,
        by: snapshot.by,
        group: snapshot.group,
        plan: snapshot.plan,
    }))
}

/// Every download that matches `query`, across every page.
pub(super) async fn listed(query: Query, downloads: &dyn Downloads) -> Vec<Snapshot> {
    let mut all = Vec::new();
    let mut after = None;
    loop {
        let page = downloads
            .list(Query {
                after: after.take(),
                ..query.clone()
            })
            .await;
        all.extend(page.items);
        match page.next {
            Some(next) => after = Some(next),
            None => return all,
        }
    }
}

/// Every id that a filter finds. A filter that cannot be read finds nothing: the route has refused
/// it before.
async fn found(filter: &str, downloads: &dyn Downloads) -> Vec<String> {
    let Ok(query) = matching(filter) else {
        return Vec::new();
    };
    listed(query, downloads)
        .await
        .into_iter()
        .map(|item| item.id)
        .collect()
}

async fn work_of(target: OperationTarget, downloads: &dyn Downloads) -> Vec<Work> {
    match target {
        OperationTarget::Ids(ids) => ids.into_iter().map(Work::Id).collect(),
        OperationTarget::Filter(filter) => found(&filter, downloads)
            .await
            .into_iter()
            .map(Work::Id)
            .collect(),
        OperationTarget::Links(links) => links
            .into_iter()
            .map(|new| Work::Link(Box::new(new)))
            .collect(),
    }
}

/// The id of an item and how it went: how to take it back, or why not.
type Done = (String, Result<Option<Undo>, Problem>);

/// Stores a new download; a link that fails is named `#` and its place in the list.
async fn store(
    new: New,
    place: usize,
    downloads: &dyn Downloads,
    undo: fn(String) -> Option<Undo>,
) -> Done {
    match downloads.add(new).await {
        Ok(id) => (id.clone(), Ok(undo(id))),
        Err(error) => (format!("#{place}"), Err(control(error))),
    }
}

/// Does the action on one existing download; returns how to take it back.
async fn change(
    action: &Action,
    id: &str,
    downloads: &dyn Downloads,
) -> Result<Option<Undo>, Problem> {
    let before = downloads
        .get(id)
        .await
        .ok_or_else(|| control(ControlError::NotFound))?;
    let own = id.to_owned();
    match action {
        Action::Pause | Action::Resume => {
            let wish = if *action == Action::Pause {
                Desired::Paused
            } else {
                Desired::Running
            };
            let done = downloads.set(id, wish, None).await;
            done.map(|()| Some(Undo::Wish(own, before.desired)))
                .map_err(control)
        }
        Action::Remove(keep) => {
            let done = downloads.remove(id, files_of(*keep), None).await;
            done.map(|()| (*keep != Keep::Delete).then(|| restore(before)))
                .map_err(control)
        }
        Action::Move(queue) => {
            let plan = Plan {
                queue: Some(queue.clone()),
                ..before.plan.clone()
            };
            let patch = Patch {
                plan: Some(plan),
                ..Patch::default()
            };
            let done = downloads.patch(id, patch, None).await;
            done.map(|()| Some(Undo::Plan(own, before.plan)))
                .map_err(control)
        }
        Action::MoveFiles(place) => {
            let patch = Patch {
                target: Some(place.clone()),
                ..Patch::default()
            };
            let back = Place {
                name: Some(before.name.clone()),
                ..before.target
            };
            let done = downloads.patch(id, patch, None).await;
            done.map(|()| Some(Undo::Place(own, back))).map_err(control)
        }
        Action::Add => Err(mismatch()),
    }
}

async fn work(action: &Action, item: Work, place: usize, downloads: &dyn Downloads) -> Done {
    match item {
        Work::Link(new) if *action == Action::Add => {
            store(*new, place, downloads, |id| Some(Undo::Added(id))).await
        }
        Work::Link(_) => (format!("#{place}"), Err(mismatch())),
        Work::Id(id) => {
            let done = change(action, &id, downloads).await;
            (id, done)
        }
    }
}

/// Puts the results together and decides whether there is something to undo.
fn finish(id: String, results: Vec<Outcome>, undo: Vec<Undo>) -> Ended {
    let until = (!undo.is_empty()).then(|| now_ms() + UNDO_LIFE.as_millis() as i64);
    Ended {
        operation: Operation {
            id,
            state: Phase::Done,
            total: results.len() as u64,
            results,
            undo_until: until.map(rfc3339),
            plan: None,
        },
        undo: until.map(|until| Undone { until, items: undo }),
    }
}

fn outcome(id: String, done: Result<(), Problem>, request: &str) -> Outcome {
    Outcome {
        id,
        ok: done.is_ok(),
        problem: done.err().map(|problem| problem_json(&problem, request)),
    }
}

const fn wish_of(action: &Action) -> Option<Desired> {
    match action {
        Action::Pause => Some(Desired::Paused),
        Action::Resume => Some(Desired::Running),
        _ => None,
    }
}

/// Runs a filtered pause or resume through [`admission::set_all`], remembering the previous wish
/// of each changed download for undo while leaving urgent-paused downloads untouched on resume.
async fn execute_all(
    id: String,
    filter: &str,
    desired: Desired,
    downloads: &dyn Downloads,
) -> Ended {
    let Ok(query) = matching(filter) else {
        return finish(id, Vec::new(), Vec::new());
    };
    let before: HashMap<String, (Desired, Option<String>)> = listed(query.clone(), downloads)
        .await
        .into_iter()
        .map(|item| (item.id, (item.desired, item.paused_by)))
        .collect();
    let (mut results, mut undo) = (Vec::new(), Vec::new());
    for (item_id, result) in admission::set_all(downloads, query, desired).await {
        if result.is_ok()
            && let Some((previous, paused_by)) = before.get(&item_id)
            && !(desired == Desired::Running && paused_by.is_some())
        {
            undo.push(Undo::Wish(item_id.clone(), *previous));
        }
        results.push(outcome(item_id, result.map_err(control), &id));
    }
    finish(id, results, undo)
}

async fn execute(input: OperationInput, downloads: &dyn Downloads) -> Ended {
    let id = new_id("op_");
    if let (Some(desired), OperationTarget::Filter(filter)) =
        (wish_of(&input.action), &input.target)
    {
        return execute_all(id, filter, desired, downloads).await;
    }
    let (mut results, mut undo) = (Vec::new(), Vec::new());
    for (place, item) in work_of(input.target, downloads)
        .await
        .into_iter()
        .enumerate()
    {
        let (item_id, done) = work(&input.action, item, place, downloads).await;
        let done = done.map(|back| undo.extend(back));
        results.push(outcome(item_id, done, &id));
    }
    finish(id, results, undo)
}

/// Works through the items one after the other; one that fails does not stop the others.
pub async fn run(op: OperationInput, downloads: Arc<dyn Downloads>) -> Operation {
    execute(op, downloads.as_ref()).await.operation
}

/// Takes one change back; returns the id of the download that the change is about now.
async fn take_back(undo: Undo, place: usize, downloads: &dyn Downloads) -> Done {
    match undo {
        Undo::Wish(id, wish) => {
            let done = downloads.set(&id, wish, None).await;
            (id, done.map(|()| None).map_err(control))
        }
        Undo::Plan(id, plan) => {
            let patch = Patch {
                plan: Some(plan),
                ..Patch::default()
            };
            let done = downloads.patch(&id, patch, None).await;
            (id, done.map(|()| None).map_err(control))
        }
        Undo::Place(id, place) => {
            let patch = Patch {
                target: Some(place),
                ..Patch::default()
            };
            let done = downloads.patch(&id, patch, None).await;
            (id, done.map(|()| None).map_err(control))
        }
        Undo::Restore(new) => store(*new, place, downloads, |_| None).await,
        Undo::Added(id) => {
            let done = downloads.remove(&id, None, None).await;
            (id, done.map(|()| None).map_err(control))
        }
        Undo::Rename(item) => (
            item.id,
            Err(
                Problem::new(StatusCode::SERVICE_UNAVAILABLE, "engine.not_ready")
                    .with("part", "files"),
            ),
        ),
    }
}

/// The operation that undoes another; it cannot be undone itself.
async fn reversed(undone: Undone, downloads: &dyn Downloads) -> Ended {
    let id = new_id("op_");
    let mut results = Vec::new();
    for (place, undo) in undone.items.into_iter().enumerate() {
        let (item_id, done) = take_back(undo, place, downloads).await;
        results.push(outcome(item_id, done.map(drop), &id));
    }
    finish(id, results, Vec::new())
}

fn invalid(field: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "operation.invalid").with("field", field)
}

fn final_() -> Problem {
    Problem::new(StatusCode::CONFLICT, "operation.final")
}

fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "operation.missing")
}

/// What to do.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum Verb {
    Pause,
    Resume,
    Remove,
    Move,
    Add,
    Rename,
}

/// What happens to the files of a removed download.
#[derive(Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum FilesWish {
    Keep,
    Trash,
    Delete,
}

/// An operation as a client sends it. One of `ids`, `filter` or `links` names the items.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct OperationBody {
    action: Verb,
    #[schema(value_type = String)]
    pattern: Option<String>,
    #[schema(value_type = bool)]
    dry_run: Option<bool>,
    #[schema(value_type = Target)]
    target: Option<Target>,
    #[schema(value_type = Vec<String>)]
    ids: Option<Vec<String>>,
    #[schema(value_type = String)]
    filter: Option<String>,
    #[schema(value_type = String)]
    queue: Option<String>,
    #[schema(value_type = FilesWish)]
    files: Option<FilesWish>,
    #[schema(value_type = Vec<NewDownload>)]
    links: Option<Vec<NewDownload>>,
}

impl OperationBody {
    /// A folder `target` belongs to `move` only. Rename is handled before this, so a pattern or `dry_run` here is refused.
    fn supported(&self) -> Result<(), Problem> {
        let not_yet = [
            ("action", matches!(self.action, Verb::Rename)),
            ("pattern", self.pattern.is_some()),
            ("dry_run", self.dry_run.is_some()),
            ("target", self.target.is_some() && self.action != Verb::Move),
        ];
        match not_yet.iter().find(|(_, used)| *used) {
            Some((field, _)) => Err(invalid(field)),
            None => Ok(()),
        }
    }

    fn action(&self) -> Result<Action, Problem> {
        let files = match self.files {
            None | Some(FilesWish::Keep) => Keep::Files,
            Some(FilesWish::Trash) => Keep::Trash,
            Some(FilesWish::Delete) => Keep::Delete,
        };
        match self.action {
            Verb::Pause => Ok(Action::Pause),
            Verb::Resume => Ok(Action::Resume),
            Verb::Remove => Ok(Action::Remove(files)),
            Verb::Add => Ok(Action::Add),
            Verb::Move => self.moving(),
            Verb::Rename => Err(invalid("action")),
        }
    }

    /// Move to a queue, or move the files to a folder; exactly one of the two.
    fn moving(&self) -> Result<Action, Problem> {
        match (&self.queue, &self.target) {
            (Some(queue), None) => Ok(Action::Move(queue.clone())),
            (None, Some(target)) => Ok(Action::MoveFiles(core_target(target.clone()))),
            (Some(_), Some(_)) => Err(invalid("target")),
            (None, None) => Err(invalid("queue")),
        }
    }

    /// `Some` when this body is a rename. Pattern and `dry_run` belong to rename; a folder `target` does not.
    fn rename_job(&self) -> Result<Option<rename_action::Job>, Problem> {
        if self.action != Verb::Rename {
            return Ok(None);
        }
        self.reject_rename_fields()?;
        let (ids, filter) = self.rename_selector()?;
        Ok(Some(rename_action::Job {
            pattern: self.rename_pattern()?,
            dry_run: self.dry_run.unwrap_or(false),
            ids,
            filter,
        }))
    }

    fn reject_rename_fields(&self) -> Result<(), Problem> {
        if self.target.is_some() {
            return Err(invalid("target"));
        }
        if self.files.is_some() {
            return Err(invalid("files"));
        }
        if self.queue.is_some() {
            return Err(invalid("queue"));
        }
        if self.links.is_some() {
            return Err(invalid("links"));
        }
        Ok(())
    }

    fn rename_pattern(&self) -> Result<String, Problem> {
        self.pattern
            .clone()
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| invalid("pattern"))
    }

    fn rename_selector(&self) -> Result<(Option<Vec<String>>, Option<String>), Problem> {
        match (&self.ids, &self.filter) {
            (Some(ids), None) => Ok((Some(ids.clone()), None)),
            (None, Some(filter)) => {
                matching(filter).map_err(|_| invalid("filter"))?;
                Ok((None, Some(filter.clone())))
            }
            _ => Err(invalid("target")),
        }
    }

    /// The items; exactly one of the three ways to name them, and `links` only for `add`.
    async fn items(
        self,
        adding: bool,
        api: &ApiState,
        app: &App,
    ) -> Result<OperationTarget, Problem> {
        let items = match (self.ids, self.filter, self.links) {
            (Some(ids), None, None) => OperationTarget::Ids(ids),
            (None, Some(filter), None) => {
                matching(&filter).map_err(|_| invalid("filter"))?;
                OperationTarget::Filter(filter)
            }
            (None, None, Some(links)) => OperationTarget::Links(built(links, api, app).await?),
            _ => return Err(invalid("target")),
        };
        match (&items, adding) {
            (OperationTarget::Links(_), true) => Ok(items),
            (OperationTarget::Links(_), false) => Err(invalid("links")),
            (_, true) => Err(invalid("links")),
            (_, false) => Ok(items),
        }
    }

    async fn input(self, api: &ApiState, app: &App) -> Result<OperationInput, Problem> {
        self.supported()?;
        let action = self.action()?;
        if let Action::MoveFiles(place) = &action {
            app.allow(place).await?;
        }
        let adding = action == Action::Add;
        let target = self.items(adding, api, app).await?;
        Ok(OperationInput { action, target })
    }
}

/// The downloads of the links, each in an allowed folder. A numbered link becomes several,
/// in one new bundle when the client did not name one.
async fn built(links: Vec<NewDownload>, api: &ApiState, app: &App) -> Result<Vec<New>, Problem> {
    let mut all = Vec::new();
    for link in links {
        match (link.url.as_deref(), link.curl.as_deref()) {
            (Some(raw_url), None) => {
                let urls = super::batch::expand_urls(raw_url)?;
                let group =
                    super::batch::shared_group(&api.pool, &link.group, &urls, raw_url).await?;
                for url in urls {
                    all.push(prepared(&link, &url, group.as_deref(), app).await?);
                }
            }
            (None, Some(command)) => {
                let allow_insecure = link.insecure_tls_consent.unwrap_or(false);
                let parsed =
                    xd_feature_capture::domain::curl::parse_with_consent(command, allow_insecure)
                        .map_err(super::problem::curl_error)?;
                let new = link.build_from_curl(parsed).map_err(|_| invalid("links"))?;
                app.allow(&new.target).await.map_err(|_| invalid("links"))?;
                all.push(new);
            }
            _ => return Err(invalid("links")),
        }
    }
    Ok(all)
}

async fn prepared(
    link: &NewDownload,
    url: &str,
    group: Option<&str>,
    app: &App,
) -> Result<New, Problem> {
    let mut one = link.clone();
    one.url = Some(url.to_owned());
    app.adopt_resolution(&mut one);
    if let Some(group) = group {
        one.group = Some(group.to_owned());
    }
    let new = one.build().map_err(|_| invalid("links"))?;
    app.allow(&new.target).await.map_err(|_| invalid("links"))?;
    Ok(new)
}

/// The row of an operation: when it was made and what it answered.
async fn save(api: &ApiState, ended: &Ended) -> Result<(), Problem> {
    let record = json!({ "at": now_ms(), "operation": ended.operation });
    let (id, text) = (ended.operation.id.clone(), record.to_string());
    let until = ended.undo.as_ref().map(|undone| undone.until);
    let oldest = now_ms() - KEEP.as_millis() as i64;
    api.pool
        .write(move |tx| {
            tx.execute(
                "DELETE FROM core_operation WHERE json_extract(json, '$.at') < ?1",
                params![oldest],
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO core_operation(id, json, undo_until) VALUES (?1, ?2, ?3)",
                params![id, text, until],
            )?;
            Ok(())
        })
        .await
        .map_err(Problem::from)
}

/// The operation as JSON text, as `save` kept it, when it is not older than an hour.
async fn load(api: &ApiState, id: &str) -> Result<Option<String>, Problem> {
    let id = id.to_owned();
    let oldest = now_ms() - KEEP.as_millis() as i64;
    api.pool
        .write(move |tx| {
            Ok(tx
                .query_row(
                    "SELECT json_extract(json, '$.operation') FROM core_operation WHERE id = ?1 \
                     AND json_extract(json, '$.at') >= ?2",
                    params![id, oldest],
                    |row| row.get::<_, String>(0),
                )
                .optional()?)
        })
        .await
        .map_err(Problem::from)
}

/// 202 with the operation, and where to read it.
fn accepted(operation: &Operation, location: bool) -> Response {
    let place = format!("{PREFIX}/operations/{}", operation.id);
    let headers = AppendHeaders(location.then_some((header::LOCATION, place)));
    (StatusCode::ACCEPTED, headers, Json(operation)).into_response()
}

async fn finished(
    api: &ApiState,
    app: &App,
    ended: Ended,
    location: bool,
) -> Result<Response, Problem> {
    save(api, &ended).await?;
    let answer = accepted(&ended.operation, location);
    if let Some(undone) = ended.undo {
        app.undo.put(ended.operation.id, undone);
    }
    Ok(answer)
}

fn pack(id: String, ready: rename_action::Ready, remember: bool) -> Ended {
    let items: Vec<Undo> = ready.restores.into_iter().map(Undo::Rename).collect();
    let until = (remember && !items.is_empty()).then(|| now_ms() + UNDO_LIFE.as_millis() as i64);
    Ended {
        operation: Operation {
            id,
            state: Phase::Done,
            total: ready.results.len() as u64,
            results: ready.results,
            undo_until: until.map(rfc3339),
            plan: Some(ready.plan),
        },
        undo: until.map(|until| Undone { until, items }),
    }
}

async fn make(api: &ApiState, app: &App, body: &[u8]) -> Result<Response, Problem> {
    let body: OperationBody = serde_json::from_slice(body).map_err(|_| invalid("body"))?;
    if let Some(job) = body.rename_job()? {
        let id = new_id("op_");
        let dry_run = job.dry_run;
        let ready = rename_action::perform(api, app, &job, &id).await?;
        return finished(api, app, pack(id, ready, !dry_run), true).await;
    }
    let input = body.input(api, app).await?;
    let ended = execute(input, api.downloads.as_ref()).await;
    finished(api, app, ended, true).await
}

/// Adds these downloads as one operation, the way `POST /operations` with `add` does. The answer
/// is the 202 of an operation; its results say which of the downloads were stored.
pub(super) async fn add_all(
    api: &ApiState,
    app: &App,
    items: Vec<New>,
) -> Result<Response, Problem> {
    let input = OperationInput {
        action: Action::Add,
        target: OperationTarget::Links(items),
    };
    let ended = execute(input, api.downloads.as_ref()).await;
    finished(api, app, ended, true).await
}

/// Starts an operation. One `Idempotency-Key` makes one operation; the approved file does not
/// list this header for this route yet, so it is not declared here either.
#[utoipa::path(
    post,
    path = "/operations",
    request_body = OperationBody,
    responses(
        (status = 202, description = "Accepted, still running", body = Operation,
            headers(("Location" = String))),
        (status = 404, description = "download.missing, file.missing", body = ProblemBody),
        (status = 409, description = "file.exists, file.in_use", body = ProblemBody),
        (status = 422, description = "operation.invalid, rename.conflict, rename.unfinished, batch.too_many, batch.line", body = ProblemBody),
        (status = 503, description = "engine.not_ready", body = ProblemBody),
    ),
)]
pub(super) async fn start(
    State(api): State<ApiState>,
    Extension(app): Extension<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let run = async || {
        let made = make(&api, &app, &body).await;
        made.unwrap_or_else(IntoResponse::into_response)
    };
    keyed(&api, &headers, "/operations", &body, run).await
}

/// One operation, for an hour.
#[utoipa::path(
    get,
    path = "/operations/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 200, description = "Done", body = Operation),
        (status = 404, description = "operation.missing", body = ProblemBody),
    ),
)]
pub(super) async fn read(
    State(api): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Response, Problem> {
    let text = load(&api, &id).await?.ok_or_else(missing)?;
    let json = [(header::CONTENT_TYPE, "application/json")];
    Ok((StatusCode::OK, json, text).into_response())
}

/// Undoes an operation, until `undo_until`.
#[utoipa::path(
    post,
    path = "/operations/{id}/reversals",
    params(("id" = String, Path)),
    responses(
        (status = 202, description = "Accepted, still running", body = Operation),
        (status = 409, description = "operation.final", body = ProblemBody),
    ),
)]
pub(super) async fn reverse(
    State(api): State<ApiState>,
    Extension(app): Extension<Arc<App>>,
    Path(id): Path<String>,
) -> Result<Response, Problem> {
    let undone = app
        .undo
        .take(&id)
        .filter(|undone| undone.until > now_ms())
        .ok_or_else(final_)?;
    let ended = if rename_action::only_renames(&undone.items) {
        let id = new_id("op_");
        let ready = rename_action::undo(&api, &app, &undone.items).await?;
        pack(id, ready, false)
    } else {
        reversed(undone, api.downloads.as_ref()).await
    };
    finished(&api, &app, ended, false).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_map_of_values_is_still_a_problem_body() {
        let problem = problem_json(&final_(), "op_1");
        assert_eq!(problem["code"], "operation.final");
        assert_eq!(problem["values"], json!({}));
    }
}
