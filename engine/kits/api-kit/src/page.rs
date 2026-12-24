use serde::Serialize;

/// Entries of a page when the client does not say.
pub const DEFAULT_LIMIT: usize = 100;
/// The most entries of a page.
pub const MAX_LIMIT: usize = 500;

/// The limit to use for the query parameter `limit`: [`DEFAULT_LIMIT`] when it is missing, at
/// least 1 and at most [`MAX_LIMIT`].
#[must_use]
pub fn limit(requested: Option<usize>) -> usize {
    requested.map_or(DEFAULT_LIMIT, |n| n.clamp(1, MAX_LIMIT))
}

/// The one form of a list: the entries and where the next page starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Page<T> {
    /// The entries in order.
    pub items: Vec<T>,
    /// The cursor of the next page; `None` on the last page.
    pub next: Option<String>,
}

impl<T> Page<T> {
    /// A page from rows read with a limit of `limit + 1`: a row beyond `limit` only tells that
    /// there is a next page, and the cursor of the last entry kept starts it.
    #[must_use]
    pub fn from_rows(mut rows: Vec<T>, limit: usize, cursor_of: impl Fn(&T) -> String) -> Self {
        let more = rows.len() > limit;
        rows.truncate(limit);
        let next = rows.last().filter(|_| more).map(cursor_of);
        Self { items: rows, next }
    }
}
