//! Signature V4 of Amazon: the request is described in a fixed form, hashed, and the hash is
//! signed with a key made of the secret, the day, the region and the service.
use crate::time::stamp;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use sha2::{Digest, Sha256};
use url::Url;
use xd_core::control::Secret;

/// Everything but the unreserved characters is written as `%XX`.
const STRICT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Name of the header that carries the hash of the body.
const CONTENT_HASH: &str = "x-amz-content-sha256";

/// Adds the headers `host`, `x-amz-date`, `x-amz-content-sha256` (the hash of an empty body) and
/// `authorization` to `headers`, for a request to S3. `at` is Unix seconds.
///
/// Every header that is in `headers` before the call is signed, so the request must send exactly
/// these headers.
pub fn sign(
    method: &str,
    link: &Url,
    headers: &mut Vec<(String, String)>,
    key_id: &str,
    secret: &Secret,
    region: &str,
    at: i64,
) {
    headers.push((CONTENT_HASH.to_owned(), hex(&Sha256::digest(b""))));
    sign_for("s3", method, link, headers, (key_id, secret), region, at);
}

/// Like [`sign`] for any service of Amazon. It adds `host`, `x-amz-date` and `authorization`; the
/// hash of the body is the header `x-amz-content-sha256` when there is one, else the hash of an
/// empty body.
pub fn sign_for(
    service: &str,
    method: &str,
    link: &Url,
    headers: &mut Vec<(String, String)>,
    (key_id, secret): (&str, &Secret),
    region: &str,
    at: i64,
) {
    let stamp = stamp(at);
    let day = &stamp[..8];
    headers.push(("host".to_owned(), authority(link)));
    headers.push(("x-amz-date".to_owned(), stamp.clone()));
    let (canonical, signed) = canonical_headers(headers);
    let payload = headers
        .iter()
        .find(|(name, _)| name == CONTENT_HASH)
        .map_or_else(|| hex(&Sha256::digest(b"")), |(_, value)| value.clone());
    let request = [
        method,
        &canonical_path(link),
        &canonical_query(link),
        &canonical,
        &signed,
        &payload,
    ]
    .join("\n");
    let scope = format!("{day}/{region}/{service}/aws4_request");
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",
        hex(&Sha256::digest(request.as_bytes()))
    );
    let key = [day, region, service, "aws4_request"]
        .iter()
        .fold(format!("AWS4{}", secret.0).into_bytes(), |key, part| {
            mac(&key, part.as_bytes())
        });
    let signature = hex(&mac(&key, to_sign.as_bytes()));
    headers.push((
        "authorization".to_owned(),
        format!(
            "AWS4-HMAC-SHA256 Credential={key_id}/{scope}, SignedHeaders={signed}, Signature={signature}"
        ),
    ));
}

/// `host` or `host:port`, as the request sends it.
pub(crate) fn authority(link: &Url) -> String {
    let host = link.host_str().unwrap_or_default();
    link.port()
        .map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"))
}

/// The headers as `name:value` lines, sorted by name, and the list of their names.
fn canonical_headers(headers: &[(String, String)]) -> (String, String) {
    let mut lines: Vec<(String, String)> = headers
        .iter()
        .map(|(name, value)| {
            let words: Vec<&str> = value.split_whitespace().collect();
            (name.to_ascii_lowercase(), words.join(" "))
        })
        .collect();
    lines.sort();
    let text = lines
        .iter()
        .map(|(name, value)| format!("{name}:{value}\n"))
        .collect::<String>();
    let names = lines
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(";");
    (text, names)
}

pub(crate) fn encode(text: &str) -> String {
    utf8_percent_encode(text, STRICT).to_string()
}

/// Every part of the path written once, however the link wrote it.
fn canonical_path(link: &Url) -> String {
    link.path()
        .split('/')
        .map(|part| encode(&percent_decode_str(part).decode_utf8_lossy()))
        .collect::<Vec<_>>()
        .join("/")
}

/// The pairs of the query, written once and sorted.
fn canonical_query(link: &Url) -> String {
    let mut pairs: Vec<(String, String)> = link
        .query_pairs()
        .map(|(name, value)| (encode(&name), encode(&value)))
        .collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// HMAC-SHA256 (RFC 2104), made here because it takes ten lines and cannot fail.
fn mac(key: &[u8], data: &[u8]) -> Vec<u8> {
    const BLOCK: usize = 64;
    let mut block = [0_u8; BLOCK];
    if key.len() > BLOCK {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner = Sha256::new()
        .chain_update(block.map(|byte| byte ^ 0x36))
        .chain_update(data)
        .finalize();
    Sha256::new()
        .chain_update(block.map(|byte| byte ^ 0x5c))
        .chain_update(inner)
        .finalize()
        .to_vec()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
