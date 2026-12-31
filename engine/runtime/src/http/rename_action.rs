//! The rename action of `POST /operations`: a plan, then the names on disk and in the store.
//!
//! `dry_run` returns the plan and does not touch the disk. An apply is one step: a conflict, a
//! missing download or a file that is not finished refuses the whole request. The store is what
//! `GET /downloads` reads. The supervisor keeps the old name until the engine starts again;
//! a finished download does not save again, so the new name stays.

use std::collections::BTreeSet;

use axum::http::StatusCode;
use rusqlite::{OptionalExtension, params};
use xd_api_kit::{ApiState, Problem};
use xd_core::control::{Failure, Snapshot, State, Target};
use xd_core::files::Place;
use xd_feature_library::domain::rename::{Rename, plan};
use xd_store_kit::Pool;

use super::super::App;
use super::{Outcome, Step, Undo};
use crate::http::DEFAULT_ROOT;

/// What a client asked to rename.
pub(super) struct Job {
    pub pattern: String,
    pub dry_run: bool,
    pub ids: Option<Vec<String>>,
    pub filter: Option<String>,
}

/// The rows of a rename that can be stored as an operation.
pub(super) struct Ready {
    pub results: Vec<Outcome>,
    pub plan: Vec<Step>,
    pub restores: Vec<Restore>,
}

/// Enough to put one finished file back.
#[derive(Clone, Debug)]
pub(super) struct Restore {
    pub id: String,
    pub root: String,
    pub folder: String,
    pub from: String,
    pub to: String,
    pub named: Option<String>,
}

#[derive(Clone)]
struct Row {
    id: String,
    name: String,
    root: String,
    folder: String,
    named: Option<String>,
}

impl Row {
    fn of(snapshot: Snapshot) -> Self {
        Self {
            id: snapshot.id,
            name: snapshot.name,
            root: snapshot.target.root,
            folder: snapshot.target.folder,
            named: snapshot.target.name,
        }
    }
}

enum Item {
    Missing(String),
    Busy(String),
    Ready(Row),
}

struct Change {
    id: String,
    name: String,
    named: Option<String>,
}

/// True when every stored undo is a rename, so the disk path can take them back together.
pub(super) fn only_renames(items: &[Undo]) -> bool {
    !items.is_empty() && items.iter().all(|item| matches!(item, Undo::Rename(_)))
}

/// The plan, and when `job.dry_run` is false the renamed files.
///
/// # Errors
/// `download.missing`, `rename.unfinished` or `rename.conflict` before any file moves.
/// A disk error uses the code of the files, and the names that already moved are put back.
pub(super) async fn perform(
    api: &ApiState,
    app: &App,
    job: &Job,
    operation: &str,
) -> Result<Ready, Problem> {
    let loaded = load(api, &chosen(api, job).await?).await;
    if job.dry_run {
        return Ok(preview(&loaded, &job.pattern, operation));
    }
    apply(api, app, &require_ready(&loaded)?, &job.pattern).await
}

/// Puts the renamed files back. The operation that does this cannot itself be undone.
///
/// # Errors
/// The same disk and store errors as [`perform`], after the files are put back when the store fails.
pub(super) async fn undo(api: &ApiState, app: &App, items: &[Undo]) -> Result<Ready, Problem> {
    let back = reversed(items);
    let moved = back
        .iter()
        .map(|item| {
            (
                place(&item.root, &item.folder, &item.to),
                place(&item.root, &item.folder, &item.from),
            )
        })
        .collect();
    let changes = back
        .iter()
        .map(|item| Change {
            id: item.id.clone(),
            name: item.from.clone(),
            named: item.named.clone(),
        })
        .collect();
    commit(app, &api.pool, moved, changes).await?;
    Ok(Ready {
        results: back.iter().map(|item| ok(&item.id)).collect(),
        plan: back
            .iter()
            .map(|item| Step {
                from: item.to.clone(),
                to: item.from.clone(),
                conflict: false,
            })
            .collect(),
        restores: Vec::new(),
    })
}

fn reversed(items: &[Undo]) -> Vec<Restore> {
    items
        .iter()
        .filter_map(|item| match item {
            Undo::Rename(restore) => Some(restore.clone()),
            _ => None,
        })
        .rev()
        .collect()
}

async fn chosen(api: &ApiState, job: &Job) -> Result<Vec<String>, Problem> {
    let ids = match (&job.ids, &job.filter) {
        (Some(ids), None) => ids.clone(),
        (None, Some(filter)) => super::found(filter, api.downloads.as_ref()).await,
        _ => return Err(super::invalid("target")),
    };
    Ok(unique(ids))
}

fn unique(ids: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

async fn load(api: &ApiState, ids: &[String]) -> Vec<Item> {
    let mut items = Vec::with_capacity(ids.len());
    for id in ids {
        items.push(item_of(api.downloads.get(id).await, id));
    }
    items
}

fn item_of(snapshot: Option<Snapshot>, id: &str) -> Item {
    match snapshot {
        None => Item::Missing(id.to_owned()),
        Some(snapshot) if snapshot.state != State::Completed => Item::Busy(snapshot.id),
        Some(snapshot) => Item::Ready(Row::of(snapshot)),
    }
}

fn preview(loaded: &[Item], pattern: &str, operation: &str) -> Ready {
    let mut results = Vec::new();
    let mut names = Vec::new();
    for item in loaded {
        match item {
            Item::Missing(id) => results.push(bad(id, missing_download(), operation)),
            Item::Busy(id) => results.push(bad(id, unfinished(), operation)),
            Item::Ready(row) => {
                results.push(ok(&row.id));
                names.push(row.name.clone());
            }
        }
    }
    let planned = plan(&names, pattern);
    Ready {
        results,
        plan: steps(&planned),
        restores: Vec::new(),
    }
}

fn require_ready(loaded: &[Item]) -> Result<Vec<Row>, Problem> {
    let mut rows = Vec::new();
    for item in loaded {
        match item {
            Item::Missing(_) => return Err(missing_download()),
            Item::Busy(_) => return Err(unfinished()),
            Item::Ready(row) => rows.push(row.clone()),
        }
    }
    Ok(rows)
}

async fn apply(api: &ApiState, app: &App, rows: &[Row], pattern: &str) -> Result<Ready, Problem> {
    let names: Vec<String> = rows.iter().map(|row| row.name.clone()).collect();
    let planned = plan(&names, pattern);
    if planned.iter().any(|step| step.conflict) {
        return Err(clash());
    }
    let moved = pairs(rows, &planned);
    let changes = rows
        .iter()
        .zip(&planned)
        .map(|(row, step)| Change {
            id: row.id.clone(),
            name: step.to.clone(),
            named: Some(step.to.clone()),
        })
        .collect();
    commit(app, &api.pool, moved, changes).await?;
    Ok(Ready {
        results: rows.iter().map(|row| ok(&row.id)).collect(),
        plan: steps(&planned),
        restores: restores(rows, &planned),
    })
}

async fn commit(
    app: &App,
    pool: &Pool,
    moved: Vec<(Place, Place)>,
    changes: Vec<Change>,
) -> Result<(), Problem> {
    if !moved.is_empty() {
        app.files
            .rename_finished(moved.clone())
            .await
            .map_err(disk_problem)?;
    }
    if let Err(error) = save_names(pool, changes).await {
        if !moved.is_empty() {
            let _ = app.files.rename_finished(swap(moved)).await;
        }
        return Err(error);
    }
    Ok(())
}

fn pairs(rows: &[Row], planned: &[Rename]) -> Vec<(Place, Place)> {
    rows.iter()
        .zip(planned)
        .map(|(row, step)| {
            (
                place(&row.root, &row.folder, &step.from),
                place(&row.root, &row.folder, &step.to),
            )
        })
        .collect()
}

fn restores(rows: &[Row], planned: &[Rename]) -> Vec<Restore> {
    rows.iter()
        .zip(planned)
        .map(|(row, step)| Restore {
            id: row.id.clone(),
            root: row.root.clone(),
            folder: row.folder.clone(),
            from: step.from.clone(),
            to: step.to.clone(),
            named: row.named.clone(),
        })
        .collect()
}

fn steps(planned: &[Rename]) -> Vec<Step> {
    planned
        .iter()
        .map(|step| Step {
            from: step.from.clone(),
            to: step.to.clone(),
            conflict: step.conflict,
        })
        .collect()
}

fn place(root: &str, folder: &str, name: &str) -> Place {
    let root = if root.is_empty() { DEFAULT_ROOT } else { root };
    let folder = folder.trim_matches('/');
    let path = if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    };
    Place {
        root: root.to_owned(),
        path,
    }
}

fn swap(pairs: Vec<(Place, Place)>) -> Vec<(Place, Place)> {
    pairs.into_iter().map(|(from, to)| (to, from)).collect()
}

fn ok(id: &str) -> Outcome {
    Outcome {
        id: id.to_owned(),
        ok: true,
        problem: None,
    }
}

fn bad(id: &str, problem: Problem, operation: &str) -> Outcome {
    super::outcome(id.to_owned(), Err(problem), operation)
}

fn missing_download() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "download.missing")
}

fn unfinished() -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "rename.unfinished")
}

fn clash() -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "rename.conflict")
}

fn disk_problem(failure: Failure) -> Problem {
    Problem::from_failure(status_of(&failure.code), failure)
}

fn status_of(code: &str) -> StatusCode {
    match code {
        "download.missing" | "file.missing" => StatusCode::NOT_FOUND,
        "file.exists" | "file.in_use" => StatusCode::CONFLICT,
        "engine.not_ready" | "store.busy" => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::UNPROCESSABLE_ENTITY,
    }
}

async fn save_names(pool: &Pool, changes: Vec<Change>) -> Result<(), Problem> {
    if changes.is_empty() {
        return Ok(());
    }
    let saved = pool
        .write(move |tx| write_names(tx, &changes))
        .await
        .map_err(Problem::from)?;
    saved.then_some(()).ok_or_else(missing_download)
}

fn write_names(
    tx: &xd_store_kit::Tx<'_>,
    changes: &[Change],
) -> Result<bool, xd_store_kit::StoreError> {
    if !all_present(tx, changes)? {
        return Ok(false);
    }
    for change in changes {
        write_one(tx, change)?;
    }
    Ok(true)
}

fn all_present(
    tx: &xd_store_kit::Tx<'_>,
    changes: &[Change],
) -> Result<bool, xd_store_kit::StoreError> {
    for change in changes {
        let found: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM core_download WHERE id = ?1",
                params![change.id],
                |row| row.get(0),
            )
            .optional()?;
        if found.is_none() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn write_one(tx: &xd_store_kit::Tx<'_>, change: &Change) -> Result<(), xd_store_kit::StoreError> {
    let (site, target_json) = tx.query_row(
        "SELECT site, target_json FROM core_download WHERE id = ?1",
        params![change.id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    let text = target_text(&target_json, change.named.clone()).map_err(sql_of)?;
    let folded = xd_feature_library::fold(&format!("{} {site}", change.name));
    tx.execute(
        "UPDATE core_download SET name = ?1, target_json = ?2, revision = revision + 1 WHERE id = ?3",
        params![change.name, text, change.id],
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO library_search(download_id, folded) VALUES (?1, ?2)",
        params![change.id, folded],
    )?;
    Ok(())
}

fn target_text(json: &str, name: Option<String>) -> Result<String, serde_json::Error> {
    let mut target: Target = serde_json::from_str(json)?;
    target.name = name;
    serde_json::to_string(&target)
}

fn sql_of(error: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}
