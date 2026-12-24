//! The name of the file: the header of the server, then the address, then "download".
use hyper::{HeaderMap, header::CONTENT_DISPOSITION};
use percent_encoding::percent_decode_str;
use url::Url;

/// Name of the file as the server or the link gives it. It is not yet cleaned (see XDWL-167).
///
/// Order: `Content-Disposition` (RFC 6266, `filename*` before `filename`), the last part of the
/// final address, then `download`.
pub fn file_name(headers: &HeaderMap, url: &str) -> String {
    from_disposition(headers)
        .or_else(|| from_url(url))
        .unwrap_or_else(|| "download".to_owned())
}

fn from_disposition(headers: &HeaderMap) -> Option<String> {
    let text = decode_header(headers.get(CONTENT_DISPOSITION)?.as_bytes());
    let params: Vec<(String, String)> = split_params(&text)
        .iter()
        .skip(1)
        .filter_map(|part| part.split_once('='))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), unquote(value.trim())))
        .collect();
    let find = |key: &str| {
        params
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
    };
    find("filename*")
        .and_then(|value| ext_value(&value))
        .filter(|name| !name.is_empty())
        .or_else(|| find("filename").filter(|name| !name.is_empty()))
}

/// A header holds bytes: UTF-8 when it can be, otherwise ISO-8859-1.
fn decode_header(raw: &[u8]) -> String {
    String::from_utf8(raw.to_vec()).unwrap_or_else(|_| latin_1(raw))
}

fn latin_1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| char::from(*byte)).collect()
}

/// Splits at `;` outside quotes. The first part is the kind (`attachment`).
fn split_params(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for ch in text.chars() {
        if ch == ';' && !quoted {
            parts.push(std::mem::take(&mut current));
            continue;
        }
        (quoted, escaped) = next_state(quoted, escaped, ch);
        current.push(ch);
    }
    parts.push(current);
    parts
}

fn next_state(quoted: bool, escaped: bool, ch: char) -> (bool, bool) {
    if escaped {
        (quoted, false)
    } else if ch == '\\' && quoted {
        (quoted, true)
    } else if ch == '"' {
        (!quoted, false)
    } else {
        (quoted, false)
    }
}

fn unquote(value: &str) -> String {
    let Some(inner) = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    else {
        return value.to_owned();
    };
    let mut out = String::new();
    let mut escaped = false;
    for ch in inner.chars() {
        if !escaped && ch == '\\' {
            escaped = true;
        } else {
            out.push(ch);
            escaped = false;
        }
    }
    out
}

/// RFC 5987: `charset'language'percent-encoded`. Only UTF-8 and ISO-8859-1 are known.
fn ext_value(value: &str) -> Option<String> {
    let mut parts = value.splitn(3, '\'');
    let charset = parts.next().unwrap_or_default();
    let (_language, encoded) = (parts.next()?, parts.next()?);
    let bytes: Vec<u8> = percent_decode_str(encoded).collect();
    if charset.eq_ignore_ascii_case("utf-8") {
        String::from_utf8(bytes).ok()
    } else if charset.eq_ignore_ascii_case("iso-8859-1") {
        Some(latin_1(&bytes))
    } else {
        None
    }
}

fn from_url(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let last = parsed.path_segments()?.next_back().unwrap_or_default();
    let name = percent_decode_str(last).decode_utf8_lossy().into_owned();
    (!name.is_empty()).then_some(name)
}
