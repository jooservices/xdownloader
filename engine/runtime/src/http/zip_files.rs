//! `GET` and `PATCH /downloads/{id}/files`: the files inside a ZIP, also while it is loading, and
//! the choice of the ones to keep.
//!
//! The list comes from the central directory at the end of the ZIP (`zip_index` of the library).
//! What is on the disk is read from the unfinished file; the end of the file, which a download that
//! goes from the start has not loaded yet, is fetched from the server with the source of the
//! download (see [`crate::range_read`]). The choice is stored as the files that are turned off, so
//! a file that nobody touched is selected. Extracting the chosen files is not done here.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::response::Json;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{ApiState, Guarded, Problem, Role, Routes};
use xd_core::control::{Failure, Snapshot, State as DownloadState};
use xd_core::resume::{Mark, SavedPiece};
use xd_core::source::Item;
use xd_feature_library::domain::zip_index::{ZipEntry, entries};

use super::App;
use super::support::parse;
use super::wire::ProblemBody;
use crate::range_read::{PartFiles, Remote};
use crate::transfer::choose as choose_source;

/// The guarded routes of the files of a ZIP. Everybody who signed in sees the list; a member
/// chooses the files, like the other changes of a download.
pub fn mount(app: Arc<App>) -> Vec<Routes> {
    let router = OpenApiRouter::new()
        .routes(routes!(list, choose))
        .layer(Extension(app));
    xd_api_kit::guard(vec![Guarded {
        routes: Routes {
            module: "library",
            router,
        },
        needs: BTreeMap::from([
            ((Method::GET, "/downloads/{id}/files"), Role::Viewer),
            ((Method::PATCH, "/downloads/{id}/files"), Role::Member),
        ]),
    }])
}

/// One file inside the ZIP.
#[derive(Serialize, ToSchema)]
pub(super) struct FileEntry {
    path: String,
    /// The size when unpacked.
    size: u64,
    selected: bool,
    /// The part of `size` whose packed bytes are on the disk.
    done: u64,
    encrypted: bool,
}

/// The files to turn on or off.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Choice {
    paths: Vec<String>,
    selected: bool,
}

/// The status that the API file gives to a code that reading the list can end with.
fn refused(failure: Failure) -> Problem {
    let status = match failure.code.as_str() {
        "zip.damaged" | "zip.not_a_zip" => StatusCode::UNPROCESSABLE_ENTITY,
        "source.changed" => StatusCode::CONFLICT,
        "source.sign_in" => StatusCode::UNAUTHORIZED,
        "file.missing" => StatusCode::NOT_FOUND,
        _ => StatusCode::BAD_GATEWAY,
    };
    Problem::from_failure(status, failure)
}

/// No file is chosen, or one that is not in the ZIP.
fn none() -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "files.none")
}

/// How many bytes of `entry` are on the disk, scaled to its unpacked size.
fn done_of(entry: &ZipEntry, pieces: &[SavedPiece]) -> u64 {
    let present: u64 = pieces
        .iter()
        .map(|piece| {
            let start = piece.start.max(entry.packed.start);
            let end = piece.start.saturating_add(piece.done).min(entry.packed.end);
            end.saturating_sub(start)
        })
        .sum();
    let length = (entry.packed.end - entry.packed.start).max(1);
    let scaled = u128::from(entry.size) * u128::from(present) / u128::from(length);
    u64::try_from(scaled).unwrap_or(entry.size)
}

fn rows(all: &[ZipEntry], pieces: &[SavedPiece], off: &BTreeSet<String>) -> Vec<FileEntry> {
    all.iter()
        .map(|entry| FileEntry {
            path: entry.name.clone(),
            size: entry.size,
            selected: !off.contains(&entry.name),
            done: done_of(entry, pieces),
            encrypted: entry.encrypted,
        })
        .collect()
}

/// The file as the mark knows it, for a request to the server.
fn item_of(download: &Snapshot, mark: Option<&Mark>) -> Item {
    Item {
        name: download.name.clone(),
        size: download.size,
        validator: mark.and_then(|mark| mark.validator.clone()),
        modified: mark.and_then(|mark| mark.modified),
        content_type: None,
        digests: Vec::new(),
        mirrors: Vec::new(),
    }
}

impl App {
    /// The reader of the bytes of the download: the disk first, the server for the rest.
    async fn part_files(
        &self,
        download: &Snapshot,
    ) -> Result<(PartFiles, Vec<SavedPiece>), Problem> {
        let stored = self.stored(download).await?;
        let item = item_of(download, stored.mark.as_ref());
        let chosen = choose_source(&self.registry, download).await;
        let remote = chosen.map(|(source, lane)| Remote {
            source,
            lane,
            request: download.request.clone(),
            item,
        });
        let reader = PartFiles {
            disk: self.files.open(&stored.place).await.ok(),
            pieces: stored.pieces.clone(),
            remote,
        };
        Ok((reader, stored.pieces))
    }

    /// The files of the ZIP. A list that was read is kept for a while: the end of a file does not
    /// change, so a second look costs nothing on the wire.
    async fn zip_entries(&self, download: &Snapshot) -> Result<Arc<Vec<ZipEntry>>, Problem> {
        let size = download.size.unwrap_or(0);
        let key = format!("{}:{size}", download.id);
        if let Some(known) = self.listings.get(&key) {
            return Ok(known);
        }
        let (reader, _) = self.part_files(download).await?;
        let found = entries(&reader, size)
            .await
            .map_err(|error| refused(error.failure()))?;
        let found = Arc::new(found);
        self.listings.put(key, found.clone());
        Ok(found)
    }

    /// The list with the choice and the progress.
    async fn file_rows(
        &self,
        api: &ApiState,
        download: &Snapshot,
    ) -> Result<Vec<FileEntry>, Problem> {
        let all = self.zip_entries(download).await?;
        let off = turned_off(api, &download.id).await?;
        let pieces = self.stored(download).await?.pieces;
        Ok(rows(&all, &pieces, &off))
    }
}

/// The files of the download that the user turned off.
async fn turned_off(api: &ApiState, id: &str) -> Result<BTreeSet<String>, Problem> {
    let id = id.to_owned();
    let off = api
        .pool
        .read(move |c| {
            let mut ask = c.prepare("SELECT path FROM core_choice WHERE download_id = ?1")?;
            let found = ask.query_map(params![id], |row| row.get::<_, String>(0))?;
            Ok(found.collect::<Result<BTreeSet<_>, _>>()?)
        })
        .await?;
    Ok(off)
}

async fn save_off(api: &ApiState, id: &str, off: BTreeSet<String>) -> Result<(), Problem> {
    let id = id.to_owned();
    api.pool
        .write(move |tx| {
            tx.execute(
                "DELETE FROM core_choice WHERE download_id = ?1",
                params![id],
            )?;
            for path in &off {
                tx.execute(
                    "INSERT INTO core_choice(download_id, path) VALUES (?1, ?2)",
                    params![id, path],
                )?;
            }
            Ok(())
        })
        .await?;
    Ok(())
}

/// The files inside a ZIP, with what is chosen and how much is loaded.
#[utoipa::path(
    get,
    path = "/downloads/{id}/files",
    params(("id" = String, Path)),
    responses(
        (status = 200, description = "Done", body = Vec<FileEntry>),
        (status = 401, description = "access.no_key", body = ProblemBody),
        (status = 403, description = "access.denied", body = ProblemBody),
        (status = 404, description = "download.missing", body = ProblemBody),
        (status = 409, description = "source.changed", body = ProblemBody),
        (status = 422, description = "zip.damaged", body = ProblemBody),
        (status = 502, description = "source.unreachable", body = ProblemBody),
    ),
)]
pub(super) async fn list(
    Extension(app): Extension<Arc<App>>,
    State(api): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<FileEntry>>, Problem> {
    let download = app.download(&id).await?;
    Ok(Json(app.file_rows(&api, &download).await?))
}

/// Turns files of the ZIP on or off.
#[utoipa::path(
    patch,
    path = "/downloads/{id}/files",
    params(("id" = String, Path)),
    request_body = Choice,
    responses(
        (status = 200, description = "Done", body = Vec<FileEntry>),
        (status = 401, description = "access.no_key", body = ProblemBody),
        (status = 403, description = "access.denied", body = ProblemBody),
        (status = 404, description = "download.missing", body = ProblemBody),
        (status = 409, description = "files.fixed", body = ProblemBody),
        (status = 422, description = "files.none", body = ProblemBody),
        (status = 502, description = "source.unreachable", body = ProblemBody),
    ),
)]
pub(super) async fn choose(
    Extension(app): Extension<Arc<App>>,
    State(api): State<ApiState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Vec<FileEntry>>, Problem> {
    let download = app.download(&id).await?;
    if download.state == DownloadState::Completed {
        return Err(Problem::new(StatusCode::CONFLICT, "files.fixed"));
    }
    let choice: Choice = parse(&body)?;
    let all = app.zip_entries(&download).await?;
    let known: BTreeSet<&str> = all.iter().map(|entry| entry.name.as_str()).collect();
    if choice.paths.is_empty()
        || !choice
            .paths
            .iter()
            .all(|path| known.contains(path.as_str()))
    {
        return Err(none());
    }
    let mut off = turned_off(&api, &id).await?;
    for path in choice.paths {
        if choice.selected {
            off.remove(&path);
        } else {
            off.insert(path);
        }
    }
    if known.iter().all(|name| off.contains(*name)) {
        return Err(none());
    }
    save_off(&api, &id, off).await?;
    Ok(Json(app.file_rows(&api, &download).await?))
}
