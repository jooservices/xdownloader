//! The few tags of the answers of S3 that matter here, read without a parser: the answers are
//! flat, and a tag never nests in itself.

/// The text inside each `<tag>…</tag>`, in order.
pub(crate) fn blocks<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some((_, after)) = rest.split_once(open.as_str()) {
        let Some((inner, next)) = after.split_once(close.as_str()) else {
            break;
        };
        found.push(inner);
        rest = next;
    }
    found
}

/// The text of the first `<tag>`, with the five named entities decoded.
pub(crate) fn first(xml: &str, tag: &str) -> Option<String> {
    blocks(xml, tag).first().map(|text| unescape(text))
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}
