//! A web page sent instead of the file (failure `source.page_instead`).

/// The mark of UTF-8 that some servers write before a page.
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// True when the server sent a web page that nobody asked for: the type is `text/html` or the
/// first bytes are `<!doctype` or `<html`, and the expected name is not a page.
///
/// A page is expected when the name ends with `.html`, `.htm` or `.php`, or has no ending and the
/// user added the link by hand.
#[must_use]
pub fn is_page_instead(
    expected_name: &str,
    by_hand: bool,
    content_type: Option<&str>,
    first: &[u8],
) -> bool {
    (html_type(content_type) || html_start(first)) && !expects_page(expected_name, by_hand)
}

fn html_type(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|value| value.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/html"))
}

fn html_start(first: &[u8]) -> bool {
    let text = first.strip_prefix(BOM).unwrap_or(first).trim_ascii_start();
    [b"<!doctype".as_slice(), b"<html".as_slice()]
        .iter()
        .any(|mark| text.len() >= mark.len() && text[..mark.len()].eq_ignore_ascii_case(mark))
}

fn expects_page(name: &str, by_hand: bool) -> bool {
    match ending(name) {
        Some(ending) => ["html", "htm", "php"]
            .iter()
            .any(|page| ending.eq_ignore_ascii_case(page)),
        None => by_hand,
    }
}

/// The part after the last dot; `None` when there is none, or nothing before or after the dot.
fn ending(name: &str) -> Option<&str> {
    let (stem, ending) = name.rsplit_once('.')?;
    (!stem.is_empty() && !ending.is_empty()).then_some(ending)
}
