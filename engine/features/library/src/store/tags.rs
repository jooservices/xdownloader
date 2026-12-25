//! The tables `library_tag` and `library_note`: the tags, the note and the source page of a
//! download.

use std::collections::BTreeSet;

use axum::http::StatusCode;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use unicode_normalization::UnicodeNormalization;
use utoipa::ToSchema;
use xd_api_kit::Problem;
use xd_store_kit::{Pool, StoreError};

/// The longest tag, in characters.
const LONGEST: usize = 40;

/// A tag and the number of downloads that have it.
#[derive(Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct Tag {
    pub name: String,
    pub count: i64,
}

/// The text of a download: what `Download.tags`, `Download.note` and `Download.page_url` show.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Text {
    pub tags: Vec<String>,
    pub note: String,
    pub page_url: Option<String>,
}

/// What `PATCH /downloads/{id}` hands over; a field that is `None` stays as it is.
#[derive(Debug, Default)]
pub struct TextChange {
    /// The whole new set of tags.
    pub tags: Option<Vec<String>>,
    pub note: Option<String>,
    /// The page the file came from; an empty text takes it away.
    pub page_url: Option<String>,
}

/// The tag as it is kept: trimmed, in the form NFC, 1 to 40 characters; `None` when it is empty
/// or longer.
#[must_use]
pub fn clean_tag(text: &str) -> Option<String> {
    let tag: String = text.trim().nfc().collect();
    (1..=LONGEST).contains(&tag.chars().count()).then_some(tag)
}

fn empty() -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "tag.empty")
}

/// Every tag cleaned and without doubles; one that is empty or too long refuses all of them.
fn cleaned(list: &[String]) -> Result<BTreeSet<String>, Problem> {
    list.iter()
        .map(|text| clean_tag(text))
        .collect::<Option<BTreeSet<String>>>()
        .ok_or_else(empty)
}

/// Stores what `PATCH /downloads/{id}` hands over for the download `id`, in one transaction. The
/// caller has checked that the download is there.
///
/// # Errors
/// `tag.empty` (422) when a tag is empty or longer than 40 characters, nothing is stored then;
/// the error of the store.
pub async fn save_text(pool: &Pool, id: &str, change: TextChange) -> Result<(), Problem> {
    let tags = change.tags.map(|list| cleaned(&list)).transpose()?;
    let id = id.to_owned();
    let (note, page_url) = (
        change.note,
        change.page_url.map(|url| url.trim().to_owned()),
    );
    pool.write(move |tx| {
        if let Some(tags) = &tags {
            tx.execute("DELETE FROM library_tag WHERE download_id = ?1", params![id])?;
            for tag in tags {
                tx.execute(
                    "INSERT INTO library_tag(download_id, name) VALUES (?1, ?2)",
                    params![id, tag],
                )?;
            }
        }
        if note.is_some() || page_url.is_some() {
            tx.execute(
                "INSERT OR IGNORE INTO library_note(download_id, text, page_url) VALUES (?1, '', NULL)",
                params![id],
            )?;
            tx.execute(
                "UPDATE library_note SET text = COALESCE(?2, text), page_url = CASE WHEN ?3 IS NULL THEN page_url WHEN ?3 = '' THEN NULL ELSE ?3 END WHERE download_id = ?1",
                params![id, note, page_url],
            )?;
        }
        Ok(())
    })
    .await
    .map_err(Problem::from)
}

/// The tags, the note and the source page of the download `id`; empty when it has none.
///
/// # Errors
/// The error of the store.
pub async fn text_of(pool: &Pool, id: &str) -> Result<Text, StoreError> {
    let id = id.to_owned();
    pool.read(move |db| {
        let tags = db
            .prepare("SELECT name FROM library_tag WHERE download_id = ?1 ORDER BY name")?
            .query_map(params![id], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        let (note, page_url) = db
            .query_row(
                "SELECT text, page_url FROM library_note WHERE download_id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .unwrap_or_default();
        Ok(Text {
            tags,
            note,
            page_url,
        })
    })
    .await
}

/// Every tag with the number of downloads that have it, by name.
pub(crate) async fn tag_counts(pool: &Pool) -> Result<Vec<Tag>, StoreError> {
    pool.read(|db| {
        let tags = db
            .prepare("SELECT name, COUNT(*) FROM library_tag GROUP BY name ORDER BY name")?
            .query_map([], |row| {
                Ok(Tag {
                    name: row.get(0)?,
                    count: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<Tag>>>()?;
        Ok(tags)
    })
    .await
}

/// Takes the tag off all downloads. Was there a tag to take off?
pub(crate) async fn untag(pool: &Pool, name: &str) -> Result<bool, StoreError> {
    let name = name.to_owned();
    pool.write(move |tx| {
        let rows = tx.execute("DELETE FROM library_tag WHERE name = ?1", params![name])?;
        Ok(rows > 0)
    })
    .await
}
