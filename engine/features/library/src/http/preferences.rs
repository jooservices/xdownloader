//! `/me/preferences`: what a user has chosen for the Web UI, the same in every browser.
//!
//! The table `library_preference` holds one row per user with the choices as JSON. A user who has
//! chosen nothing gets the start values.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{ApiState, Problem, Routes};
use xd_store_kit::{Pool, StoreError};

use crate::store::OWNER;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Language {
    Vi,
    En,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Theme {
    Light,
    Dark,
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Accent {
    Teal,
    Blue,
    Violet,
    Orange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum TextSize {
    Small,
    Normal,
    Large,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
enum SpeedUnit {
    #[serde(rename = "MB/s")]
    MegabytesPerSecond,
    #[serde(rename = "Mbit/s")]
    MegabitsPerSecond,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Simple,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Column {
    Name,
    Progress,
    Size,
    Speed,
    Left,
    Added,
    Site,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum Tool {
    Add,
    PauseAll,
    ResumeAll,
    StopAfter,
    Schedule,
    Remove,
}

/// What a user has chosen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    language: Language,
    theme: Theme,
    accent: Accent,
    text_size: TextSize,
    speed_unit: SpeedUnit,
    mode: Mode,
    columns: Vec<Column>,
    toolbar: Vec<Tool>,
    sound: bool,
    ask_before_adding: bool,
    notify_when_done: bool,
    ask_before_removing: bool,
}

impl Default for Preferences {
    /// The start values. The list of columns and the toolbar start with everything on.
    fn default() -> Self {
        Self {
            language: Language::Vi,
            theme: Theme::System,
            accent: Accent::Teal,
            text_size: TextSize::Normal,
            speed_unit: SpeedUnit::MegabytesPerSecond,
            mode: Mode::Simple,
            columns: vec![
                Column::Name,
                Column::Progress,
                Column::Size,
                Column::Speed,
                Column::Left,
                Column::Added,
                Column::Site,
            ],
            toolbar: vec![
                Tool::Add,
                Tool::PauseAll,
                Tool::ResumeAll,
                Tool::StopAfter,
                Tool::Schedule,
            ],
            sound: false,
            ask_before_adding: true,
            notify_when_done: true,
            ask_before_removing: true,
        }
    }
}

fn invalid(field: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "setting.invalid").with("field", field)
}

fn damaged(error: &impl ToString) -> StoreError {
    StoreError::Damaged(error.to_string())
}

/// The choices of the user, or the start values.
async fn stored(pool: &Pool) -> Result<Preferences, StoreError> {
    let row: Option<String> = pool
        .read(|db| {
            db.query_row(
                "SELECT json FROM library_preference WHERE owner = ?1",
                params![OWNER],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::from)
        })
        .await?;
    row.map_or_else(
        || Ok(Preferences::default()),
        |json| serde_json::from_str(&json).map_err(|e| damaged(&e)),
    )
}

async fn keep(pool: &Pool, preferences: &Preferences) -> Result<(), StoreError> {
    let json = serde_json::to_string(preferences).map_err(|e| damaged(&e))?;
    pool.write(move |tx| {
        tx.execute(
            "INSERT OR REPLACE INTO library_preference(owner, json) VALUES (?1, ?2)",
            params![OWNER, json],
        )?;
        Ok(())
    })
    .await
}

/// The preferences with the fields of `change` put over them. The first field that is not one of
/// the preferences, or has a value that is not allowed, is named in the error.
fn changed(current: &Preferences, change: &Bytes) -> Result<Preferences, Problem> {
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(change) else {
        return Err(invalid("body"));
    };
    let mut next = current.clone();
    for (name, value) in fields {
        let mut trial = json!(next);
        trial[name.as_str()] = value;
        next = serde_json::from_value(trial).map_err(|_| invalid(&name))?;
    }
    Ok(next)
}

/// What the user has chosen; start values for a user who chose nothing.
#[utoipa::path(
    get,
    path = "/me/preferences",
    responses(
        (status = 200, description = "Done", body = Preferences),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
    ),
)]
pub(super) async fn read(State(api): State<ApiState>) -> Result<Json<Preferences>, Problem> {
    Ok(Json(stored(&api.pool).await?))
}

/// Changes some of the choices; the others stay. A value that is not allowed changes nothing.
#[utoipa::path(
    patch,
    path = "/me/preferences",
    request_body = Preferences,
    responses(
        (status = 200, description = "Done", body = Preferences),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
        (status = 422, description = "setting.invalid {field}", body = Problem),
    ),
)]
pub(super) async fn change(
    State(api): State<ApiState>,
    body: Bytes,
) -> Result<Json<Preferences>, Problem> {
    let next = changed(&stored(&api.pool).await?, &body)?;
    keep(&api.pool, &next).await?;
    Ok(Json(next))
}

/// The routes of the preferences, as part of the module `library`, without the `/api/v1` prefix.
#[must_use]
pub fn preferences_routes() -> Routes {
    Routes {
        module: crate::MODULE,
        router: OpenApiRouter::new().routes(routes!(read, change)),
    }
}
