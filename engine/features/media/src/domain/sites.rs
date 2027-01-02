//! Pure rules for matching video sites supported by `yt-dlp`.

use url::Url;

/// Default list of well-known video and audio host domains supported by `yt-dlp`.
pub const DEFAULT_SITES: &[&str] = &[
    "youtube.com",
    "youtu.be",
    "vimeo.com",
    "dailymotion.com",
    "twitch.tv",
    "bilibili.com",
    "nicovideo.jp",
    "soundcloud.com",
    "bandcamp.com",
    "tiktok.com",
    "rumble.com",
    "odysee.com",
];

/// Returns the default site list as owned lowercase hostnames.
#[must_use]
pub fn default_sites() -> Vec<String> {
    DEFAULT_SITES.iter().map(|s| (*s).to_owned()).collect()
}

/// Parses `link` when it is an `http` or `https` URL.
#[must_use]
pub(crate) fn parse_http_url(link: &str) -> Option<Url> {
    let url = Url::parse(link).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

/// Returns the lowercase host of an `http` or `https` URL, or `None` otherwise.
#[must_use]
pub(crate) fn http_host(link: &str) -> Option<String> {
    parse_http_url(link).and_then(|url| url.host_str().map(str::to_ascii_lowercase))
}

/// Returns `true` when `link` is a syntactically valid `http` or `https` URL.
#[must_use]
pub(crate) fn is_http_url(link: &str) -> bool {
    http_host(link).is_some()
}

fn host_matches(host: &str, domain: &str) -> bool {
    let clean = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    if clean.is_empty() {
        return false;
    }
    if host == clean {
        return true;
    }
    host.strip_suffix(&clean)
        .is_some_and(|prefix| prefix.ends_with('.'))
}

/// Returns `true` when `link` is an `http` or `https` URL whose host matches any entry in `sites`.
#[must_use]
pub fn matches_site(link: &str, sites: &[String]) -> bool {
    let Some(host) = http_host(link) else {
        return false;
    };
    sites.iter().any(|domain| host_matches(&host, domain))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_host_matches_handles_empty_leading_dot_and_subdomains() {
        assert!(!host_matches("youtube.com", ""));
        assert!(!host_matches("youtube.com", "  "));
        assert!(host_matches("www.youtube.com", ".YouTube.com"));
        assert!(host_matches("youtube.com", "youtube.com"));
        assert!(!host_matches("notyoutube.com", "youtube.com"));
    }
}
