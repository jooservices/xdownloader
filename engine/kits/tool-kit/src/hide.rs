//! Hiding of private data in everything that is written for people.
//!
//! Kept: scheme, host, file ending. Removed: user info, port, path, query, fragment, header
//! values and tokens.

use std::sync::OnceLock;

use regex::{Captures, Regex};

const HIDDEN: &str = "…";
const LONGEST_ENDING: usize = 8;
const LINK_END_MARKS: [char; 9] = ['.', ',', ';', ':', '!', '?', ')', ']', '}'];

struct Rules {
    header: Regex,
    bearer: Regex,
    link: Regex,
}

fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| Rules {
        header: Regex::new(
            r#"(?i)\b((?:set-cookie|cookie|proxy-authorization|authorization|x-api-key)["']?\s*[:=]\s*)("[^"]*"|[^\r\n]*)"#,
        )
        .expect("header rule"),
        bearer: Regex::new(r"(?i)\b(bearer\s+)[A-Za-z0-9\-._~+/]+=*").expect("bearer rule"),
        link: Regex::new(r#"[A-Za-z][A-Za-z0-9+.\-]*://[^\s"'<>]+"#).expect("link rule"),
    })
}

/// The scheme, the host and what follows the host of a link.
fn split(link: &str) -> Option<(&str, &str, &str)> {
    let (scheme, after) = link.split_once("://")?;
    let scheme_ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    let (authority, rest) = after.split_at(after.find(['/', '?', '#']).unwrap_or(after.len()));
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = if host_port.starts_with('[') {
        host_port
            .find(']')
            .map_or(host_port, |end| &host_port[..=end])
    } else {
        host_port
            .split_once(':')
            .map_or(host_port, |(host, _)| host)
    };
    (scheme_ok && !host.is_empty()).then_some((scheme, host, rest))
}

/// The file ending (with its dot) of the last path segment, when it is short and plain.
fn ending(rest: &str) -> &str {
    let path = rest.find(['?', '#']).map_or(rest, |end| &rest[..end]);
    let segment = path.rsplit_once('/').map_or(path, |(_, segment)| segment);
    segment
        .rsplit_once('.')
        .filter(|(stem, ext)| {
            !stem.is_empty()
                && !ext.is_empty()
                && ext.len() <= LONGEST_ENDING
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
        })
        .map_or("", |(stem, _)| &segment[stem.len()..])
}

/// Hides a link: only scheme, host and file ending stay.
///
/// `https://user:pw@a.com/x/y.zip?token=1` becomes `https://a.com/….zip`. Something that is
/// not a link is hidden completely.
pub fn link(link: &str) -> String {
    match split(link) {
        None => HIDDEN.to_owned(),
        Some((scheme, host, "" | "/")) => format!("{scheme}://{host}"),
        Some((scheme, host, rest)) => format!("{scheme}://{host}/{HIDDEN}{}", ending(rest)),
    }
}

fn hide_header(caps: &Captures) -> String {
    let value = if caps[2].starts_with('"') {
        "\"…\""
    } else {
        HIDDEN
    };
    format!("{}{value}", &caps[1])
}

fn hide_link(caps: &Captures) -> String {
    let found = &caps[0];
    let link_part = found.trim_end_matches(LINK_END_MARKS);
    format!("{}{}", link(link_part), &found[link_part.len()..])
}

/// Hides links, bearer tokens and the values of cookie and key headers in free text.
///
/// Text without such data comes back unchanged.
pub fn text(text: &str) -> String {
    let rules = rules();
    let text = rules.header.replace_all(text, hide_header);
    let text = rules.bearer.replace_all(&text, "${1}…");
    rules.link.replace_all(&text, hide_link).into_owned()
}
