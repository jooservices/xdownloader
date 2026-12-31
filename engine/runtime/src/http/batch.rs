//! Turns one pasted list or one numbered pattern into the links to add.
//!
//! A text with a newline is a paste: [`lines`] keeps the tokens, then each token is expanded.
//! A single line is a pattern only when [`expand`] accepts it. Brackets that are not a range,
//! including an address such as `http://[::1]/a`, stay one link. Callers pass 10_000.

use axum::http::StatusCode;
use xd_api_kit::Problem;
use xd_feature_library::domain::batch::{BatchError, expand, lines};
use xd_store_kit::Pool;

use super::problem::invalid;

/// The most links one add may create. The domain builds nothing above this.
pub(super) const LIMIT: usize = 10_000;

/// The links named by `text`.
///
/// # Errors
/// `batch.too_many` when a range, or the paste as a whole, would pass [`LIMIT`].
/// `batch.line` when a pasted line still has whitespace or a control character.
/// `link.invalid` when the paste has no link left.
pub(super) fn expand_urls(text: &str) -> Result<Vec<String>, Problem> {
    if text.contains('\n') || text.contains('\r') {
        return pasted(text);
    }
    match expand(text, LIMIT) {
        Ok(urls) => kept(urls),
        Err(BatchError::TooMany { limit }) => Err(too_many(limit)),
        Err(BatchError::Pattern { .. }) => Ok(vec![text.to_owned()]),
    }
}

fn pasted(text: &str) -> Result<Vec<String>, Problem> {
    let parsed = lines(text);
    if parsed.is_empty() {
        return Err(invalid());
    }
    let mut urls = Vec::new();
    for line in parsed {
        push_line(&mut urls, line.map_err(bad_line)?)?;
    }
    kept(urls)
}

fn bad_line(line: usize) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "batch.line").with("line", line)
}

fn push_line(urls: &mut Vec<String>, line: String) -> Result<(), Problem> {
    match expand(&line, LIMIT) {
        Ok(more) => urls.extend(more),
        Err(BatchError::TooMany { limit }) => return Err(too_many(limit)),
        Err(BatchError::Pattern { .. }) => urls.push(line),
    }
    if urls.len() > LIMIT {
        return Err(too_many(LIMIT));
    }
    Ok(())
}

fn kept(urls: Vec<String>) -> Result<Vec<String>, Problem> {
    if urls.is_empty() {
        Err(invalid())
    } else {
        Ok(urls)
    }
}

fn too_many(limit: usize) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "batch.too_many").with("limit", limit)
}

/// A short name for the bundle: the pasted text, collapsed, at most 80 characters.
pub(super) fn group_label(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = collapsed.chars().take(80).collect();
    if name.is_empty() {
        "Links".to_owned()
    } else {
        name
    }
}

/// The bundle id every link of this add shares.
///
/// One link keeps `given` and stores no bundle. Several links use `given` when the client sent
/// one, and otherwise a new bundle named from `label`.
///
/// # Errors
/// The error of the store when a new bundle cannot be saved.
pub(super) async fn shared_group(
    pool: &Pool,
    given: &Option<String>,
    urls: &[String],
    label: &str,
) -> Result<Option<String>, Problem> {
    if urls.len() < 2 {
        return Ok(given.clone());
    }
    if let Some(group) = given {
        return Ok(Some(group.clone()));
    }
    let id = xd_feature_library::open_group(pool, super::OWNER, &group_label(label)).await?;
    Ok(Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_numbered_pattern_becomes_one_link_per_step() {
        let urls = expand_urls("https://h/file[1-3].zip").unwrap();
        assert_eq!(
            urls,
            [
                "https://h/file1.zip",
                "https://h/file2.zip",
                "https://h/file3.zip"
            ]
        );
    }

    #[test]
    fn a_single_step_replaces_the_pattern() {
        assert_eq!(
            expand_urls("https://h/file[5-5].zip").unwrap(),
            ["https://h/file5.zip"]
        );
    }

    #[test]
    fn brackets_that_are_not_a_range_stay_one_link() {
        let text = "http://[::1]/a";
        assert_eq!(expand_urls(text).unwrap(), [text]);
        let odd = "https://h/a[1-].bin";
        assert_eq!(expand_urls(odd).unwrap(), [odd]);
    }

    #[test]
    fn a_range_past_the_limit_is_refused() {
        let text = format!("https://h/f[0-{}].bin", LIMIT);
        let error = expand_urls(&text).expect_err("too many");
        assert_eq!(error.code, "batch.too_many");
        assert_eq!(error.values.get("limit").map(String::as_str), Some("10000"));
    }

    #[test]
    fn a_paste_expands_each_line_and_skips_comments() {
        let text = "# notes\n\nhttps://h/a\nhttps://h/b[1-2].bin\n";
        assert_eq!(
            expand_urls(text).unwrap(),
            ["https://h/a", "https://h/b1.bin", "https://h/b2.bin"]
        );
    }

    #[test]
    fn a_paste_line_with_a_space_names_that_line() {
        let error = expand_urls("https://h/a\nhttps://h/a b\n").expect_err("line");
        assert_eq!(error.code, "batch.line");
        assert_eq!(error.values.get("line").map(String::as_str), Some("2"));
    }

    #[test]
    fn a_paste_with_no_link_is_invalid() {
        assert_eq!(
            expand_urls("\n# only\n").expect_err("empty").code,
            "link.invalid"
        );
    }

    #[test]
    fn the_bundle_name_is_short_and_never_empty() {
        assert_eq!(group_label("  a   b  "), "a b");
        assert_eq!(group_label(" \n "), "Links");
        assert_eq!(group_label(&"x".repeat(90)).chars().count(), 80);
    }
}
