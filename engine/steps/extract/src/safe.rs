//! The one rule for the name of an entry.

/// The name of an entry as a relative path with `/`, or `None` when it must not be written.
///
/// Refused: a name that climbs (`..`), starts at a root (`/`, `\`), names a drive or a stream
/// (any `:`), holds a control character, or has nothing left after it is cleaned. Cleaned: `\`
/// becomes `/`, empty and `.` parts and a trailing `/` go.
pub fn safe(entry: &str) -> Option<String> {
    if entry.contains(':') || entry.chars().any(char::is_control) {
        return None;
    }
    let unified = entry.replace('\\', "/");
    if unified.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for part in unified.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            other => parts.push(other),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}
