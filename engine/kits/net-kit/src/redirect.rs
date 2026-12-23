use url::Url;
use xd_core::control::Failure;

/// Resolves a redirect and removes credentials when its origin changes.
pub fn next_hop(
    from: &Url,
    location: &str,
    headers: &[(String, String)],
    hop: u8,
) -> Result<(Url, Vec<(String, String)>), Failure> {
    if hop >= 10 {
        return Err(Failure::new("source.redirects"));
    }
    let to = from
        .join(location)
        .map_err(|_| Failure::new("source.redirects"))?;
    let next_headers = if from.origin() == to.origin() {
        headers.to_vec()
    } else {
        headers
            .iter()
            .filter(|(name, _)| !is_private_header(name))
            .cloned()
            .collect()
    };
    Ok((to, next_headers))
}

fn is_private_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("cookie")
        || name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("proxy-authorization")
}
