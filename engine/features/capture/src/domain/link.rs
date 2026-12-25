//! What a link looks like before any server is asked.

/// `scheme://host...` without spaces or control characters.
pub fn well_formed(link: &str) -> bool {
    let Some((scheme, rest)) = link.split_once("://") else {
        return false;
    };
    let scheme_ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    let host_ok = !rest.starts_with(['/', '?', '#']) && !rest.is_empty();
    scheme_ok && host_ok && !link.chars().any(|c| c.is_whitespace() || c.is_control())
}
