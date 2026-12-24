//! `POST /downloads/{id}/openings`: open a finished file, or its folder, on the computer of the
//! engine. Only a request that comes from this computer may do it.
use std::path::PathBuf;
use std::sync::Arc;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::Path;
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::ToSchema;
use xd_api_kit::Problem;
use xd_core::control::{Snapshot, State};
use xd_feature_library::Local;

use super::App;
use super::content::missing;
use super::support::parse;
use super::wire::ProblemBody;
use crate::transfer::final_place;

/// What to open.
#[derive(Clone, Copy, Debug, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum What {
    /// The file with its program.
    File,
    /// The folder in the file manager.
    Folder,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Opening {
    what: What,
    /// A file that a scan or a checksum refused is opened only with this; no step of the engine
    /// refuses a file yet, so it changes nothing today.
    #[serde(rename = "accept_risk")]
    #[schema(value_type = bool)]
    _accept_risk: Option<bool>,
}

impl App {
    /// The place of a finished file on this computer.
    fn on_disk(&self, download: &Snapshot) -> PathBuf {
        PathBuf::from(&self.folder).join(final_place(download).path)
    }
}

fn not_local() -> Problem {
    Problem::new(StatusCode::FORBIDDEN, "access.not_local")
}

/// Opens the file or its folder with the programs of this computer.
#[utoipa::path(
    post,
    path = "/downloads/{id}/openings",
    params(("id" = String, Path)),
    request_body = Opening,
    responses(
        (status = 204, description = "Done"),
        (status = 401, description = "access.no_key", body = ProblemBody),
        (status = 403, description = "access.not_local, access.denied", body = ProblemBody),
        (status = 404, description = "file.missing", body = ProblemBody),
        (status = 409, description = "scan.infected {name}, checksum.mismatch", body = ProblemBody),
    ),
)]
pub(super) async fn open(
    Extension(app): Extension<Arc<App>>,
    local: Option<Extension<Local>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<StatusCode, Problem> {
    local.map(drop).ok_or_else(not_local)?;
    let wanted: Opening = parse(&body)?;
    let download = app.download(&id).await?;
    let path = app.on_disk(&download);
    let there = tokio::fs::try_exists(&path).await.unwrap_or(false);
    if download.state != State::Completed || !there {
        return Err(missing());
    }
    let os = &app.desk.os;
    let done = match wanted.what {
        What::File => os.open(&path),
        What::Folder => os.show_in_folder(&path),
    };
    done.map_err(|failure| Problem::from_failure(StatusCode::INTERNAL_SERVER_ERROR, failure))?;
    Ok(StatusCode::NO_CONTENT)
}
