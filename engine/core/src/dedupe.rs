//! Link normalisation and duplicate-link lookup.
//!
//! Two links refer to the same resource when their [`normal`] forms match: lower-case scheme and
//! host, default port and fragment removed, and the query string kept as it is.
use crate::control::Snapshot;

/// Brings `link` into one comparison form: lower-case scheme and host, default port and fragment
/// removed, and the query string kept as it is.
///
/// Userinfo and path keep their original casing; non-default ports are preserved.
pub fn normal(link: &str) -> String {
    let without_fragment = strip_fragment(link);
    let (head, query) = split_query(without_fragment);
    let mut out = normalize_head(head);
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    out
}

/// Id of an existing download in `existing` whose link has the same [`normal`] form as `link`, or
/// `None` when none matches (or when `normal(link)` is empty).
///
/// When several downloads share the same normal form (for example after redownloading a finished
/// file with [`crate::supervisor::Supervisor::again`]), the newest one (`added_at`, then `id`) is
/// returned so the result is independent of input order.
pub fn duplicate_of(link: &str, existing: &[Snapshot]) -> Option<String> {
    let wanted = normal(link);
    if wanted.is_empty() {
        return None;
    }
    existing
        .iter()
        .filter(|item| normal(&item.request.link) == wanted)
        .max_by(|a, b| (a.added_at, a.id.as_str()).cmp(&(b.added_at, b.id.as_str())))
        .map(|item| item.id.clone())
}

fn strip_fragment(link: &str) -> &str {
    match link.split_once('#') {
        Some((before, _)) => before,
        None => link,
    }
}

fn split_query(link: &str) -> (&str, Option<&str>) {
    match link.split_once('?') {
        Some((before, query)) => (before, Some(query)),
        None => (link, None),
    }
}

fn normalize_head(head: &str) -> String {
    if let Some((raw_scheme, rest)) = head.split_once("://")
        && is_scheme(raw_scheme)
    {
        let scheme = raw_scheme.to_ascii_lowercase();
        let (authority, path) = split_authority(rest);
        let norm_authority = normalize_authority(&scheme, authority);
        return format!("{scheme}://{norm_authority}{path}");
    }
    if let Some((raw_scheme, rest)) = head.split_once(':')
        && is_scheme(raw_scheme)
    {
        let scheme = raw_scheme.to_ascii_lowercase();
        return format!("{scheme}:{rest}");
    }
    head.to_owned()
}

fn is_scheme(text: &str) -> bool {
    let mut bytes = text.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn split_authority(rest: &str) -> (&str, &str) {
    match rest.find('/') {
        Some(slash) => rest.split_at(slash),
        None => (rest, ""),
    }
}

fn normalize_authority(scheme: &str, authority: &str) -> String {
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((user, rest)) => (Some(user), rest),
        None => (None, authority),
    };
    let (host, port) = split_host_port(hostport);
    let host = host.to_lowercase();
    let mut out = String::with_capacity(authority.len());
    if let Some(user) = userinfo {
        out.push_str(user);
        out.push('@');
    }
    out.push_str(&host);
    if let Some(port) = port.filter(|p| keep_port(scheme, p)) {
        out.push(':');
        out.push_str(port);
    }
    out
}

fn split_host_port(hostport: &str) -> (&str, Option<&str>) {
    if let Some(end) = hostport.strip_prefix('[').and_then(|s| s.find(']')) {
        let (host, rest) = hostport.split_at(end + 2);
        if rest.is_empty() {
            return (host, None);
        }
        if let Some(port) = rest.strip_prefix(':') {
            return (host, Some(port));
        }
        return (hostport, None);
    }
    match hostport.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => (host, Some(port)),
        _ => (hostport, None),
    }
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        "ftp" => Some(21),
        "sftp" => Some(22),
        _ => None,
    }
}

fn keep_port(scheme: &str, port: &str) -> bool {
    if port.is_empty() {
        return false;
    }
    match (default_port(scheme), port.parse::<u16>().ok()) {
        (Some(default), Some(given)) => given != default,
        _ => true,
    }
}
