//! Cookies of the browser, read from a Netscape `cookies.txt`, and the choice of the ones that
//! belong to one link. A value is never printed: `Cookie` has no `Debug` that shows it.
use crate::{HttpSource, ntlm::secret_failure};
use std::{fmt, time::SystemTime};
use url::{Host, Url};
use xd_core::source::{Request, SourceError};

const HTTP_ONLY_PREFIX: &str = "#HttpOnly_";

/// A reference in the store that starts like this holds a cookie file (`POST /cookies` makes
/// them); any other reference holds a password, and the store is not opened for it until a
/// server asks for a sign-in.
pub const COOKIE_REFERENCE_PREFIX: &str = "ck_";

/// One line of a `cookies.txt`.
#[derive(Clone, PartialEq, Eq)]
pub struct Cookie {
    /// Lower case, without the leading dot.
    pub domain: String,
    pub include_subdomains: bool,
    pub path: String,
    pub secure: bool,
    /// Seconds since 1970; `None` is a session cookie (`0` in the file).
    pub expires: Option<i64>,
    pub name: String,
    pub value: String,
    /// The line had the prefix `#HttpOnly_`. It changes nothing for a download; it is kept so
    /// that a stored file reads back the same.
    pub http_only: bool,
}

impl fmt::Debug for Cookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cookie")
            .field("domain", &self.domain)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// The first line (counted from 1) that is not a cookie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineError {
    pub line: usize,
}

impl Cookie {
    /// The line of the file that reads back as this cookie.
    #[must_use]
    pub fn to_line(&self) -> String {
        let prefix = if self.http_only { HTTP_ONLY_PREFIX } else { "" };
        let dot = if self.include_subdomains { "." } else { "" };
        format!(
            "{prefix}{dot}{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.domain,
            flag(self.include_subdomains),
            self.path,
            flag(self.secure),
            self.expires.unwrap_or(0),
            self.name,
            self.value
        )
    }
}

fn flag(on: bool) -> &'static str {
    if on { "TRUE" } else { "FALSE" }
}

/// Reads a Netscape cookie file. Comments, empty lines and a byte order mark at the start are
/// skipped; `#HttpOnly_` starts a cookie line, not a comment.
///
/// # Errors
/// The line number (from 1) of the first line that is not a cookie.
pub fn parse_netscape(text: &str) -> Result<Vec<Cookie>, LineError> {
    let mut cookies = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let raw = if index == 0 {
            raw.strip_prefix('\u{feff}').unwrap_or(raw)
        } else {
            raw
        };
        if let Some(cookie) = parse_line(raw).map_err(|()| LineError { line: index + 1 })? {
            cookies.push(cookie);
        }
    }
    Ok(cookies)
}

fn parse_line(line: &str) -> Result<Option<Cookie>, ()> {
    if line.trim().is_empty() {
        return Ok(None);
    }
    if let Some(rest) = line.strip_prefix(HTTP_ONLY_PREFIX) {
        return fields(rest, true).map(Some).ok_or(());
    }
    if line.trim_start().starts_with('#') {
        return Ok(None);
    }
    fields(line, false).map(Some).ok_or(())
}

fn fields(body: &str, http_only: bool) -> Option<Cookie> {
    let parts: Vec<&str> = body.split('\t').collect();
    let [domain, subdomains, path, secure, expires, name, value] = parts[..] else {
        return None;
    };
    let expires: i64 = expires.parse().ok().filter(|seconds| *seconds >= 0)?;
    if !is_valid_path(path) || !is_valid_name(name) || has_control(value) {
        return None;
    }
    Some(Cookie {
        domain: normalize_domain(domain)?,
        include_subdomains: bool_of(subdomains)?,
        path: path.to_owned(),
        secure: bool_of(secure)?,
        expires: (expires != 0).then_some(expires),
        name: name.to_owned(),
        value: value.to_owned(),
        http_only,
    })
}

fn bool_of(raw: &str) -> Option<bool> {
    if raw.eq_ignore_ascii_case("TRUE") {
        Some(true)
    } else if raw.eq_ignore_ascii_case("FALSE") {
        Some(false)
    } else {
        None
    }
}

fn has_control(raw: &str) -> bool {
    raw.bytes().any(|b| b.is_ascii_control())
}

fn normalize_domain(raw: &str) -> Option<String> {
    let bad = raw.is_empty()
        || has_control(raw)
        || raw
            .chars()
            .any(|c| c.is_whitespace() || "/?#@\\".contains(c));
    let trimmed = raw.trim_start_matches('.').to_ascii_lowercase();
    let valid = !bad && !trimmed.is_empty() && !trimmed.ends_with('.') && !trimmed.contains("..");
    valid.then_some(trimmed)
}

fn is_valid_path(raw: &str) -> bool {
    raw.starts_with('/') && !has_control(raw)
}

fn is_valid_name(raw: &str) -> bool {
    !raw.is_empty()
        && !has_control(raw)
        && !raw
            .chars()
            .any(|c| c.is_whitespace() || c == '=' || c == ';')
}

/// The cookies that `link` may carry at the time `now` (seconds since 1970): the domain fits
/// (for an address of numbers only the same one), the path is a prefix of the path of the link,
/// `secure` ones only on `https`, and none that has expired. The longest path comes first.
#[must_use]
pub fn for_link<'a>(all: &'a [Cookie], link: &Url, now: i64) -> Vec<&'a Cookie> {
    let Some(host) = link.host() else {
        return Vec::new();
    };
    let host = match host {
        Host::Domain(name) => Named::Name(name.to_ascii_lowercase()),
        Host::Ipv4(address) => Named::Number(address.to_string()),
        Host::Ipv6(address) => Named::Number(address.to_string()),
    };
    let https = link.scheme() == "https";
    let mut found: Vec<&Cookie> = all
        .iter()
        .filter(|cookie| {
            domain_fits(cookie, &host)
                && path_fits(&cookie.path, link.path())
                && (https || !cookie.secure)
                && cookie.expires.is_none_or(|end| end > now)
        })
        .collect();
    found.sort_by_key(|cookie| std::cmp::Reverse(cookie.path.len()));
    found
}

enum Named {
    Name(String),
    Number(String),
}

fn domain_fits(cookie: &Cookie, host: &Named) -> bool {
    match host {
        Named::Number(address) => cookie.domain.trim_matches(['[', ']']) == address,
        Named::Name(name) => {
            *name == cookie.domain
                || (cookie.include_subdomains
                    && name
                        .strip_suffix(cookie.domain.as_str())
                        .is_some_and(|front| front.ends_with('.')))
        }
    }
}

/// `/a` fits `/a`, `/a/b` and `/a/`, but not `/ab`.
fn path_fits(cookie_path: &str, link_path: &str) -> bool {
    match link_path.strip_prefix(cookie_path) {
        None => false,
        Some(rest) => rest.is_empty() || cookie_path.ends_with('/') || rest.starts_with('/'),
    }
}

/// The value of one `Cookie` header, `name=value; name=value`, or `None` when there is no cookie.
#[must_use]
pub fn header_value(cookies: &[&Cookie]) -> Option<String> {
    let parts: Vec<String> = cookies
        .iter()
        .map(|cookie| format!("{}={}", cookie.name, cookie.value))
        .collect();
    (!parts.is_empty()).then(|| parts.join("; "))
}

impl HttpSource {
    /// The cookies a request carries, when its `credential` names a cookie file in the store
    /// ([`COOKIE_REFERENCE_PREFIX`]). Any other reference, a request without a credential, a
    /// source without a store, and a secret that is not a cookie file give `None`.
    pub(crate) async fn cookie_jar(
        &self,
        req: &Request,
    ) -> Result<Option<Vec<Cookie>>, SourceError> {
        let reference = req
            .credential
            .as_deref()
            .filter(|reference| reference.starts_with(COOKIE_REFERENCE_PREFIX));
        let (Some(reference), Some(store)) = (reference, self.secrets.as_ref()) else {
            return Ok(None);
        };
        let secret = store.open(reference).await.map_err(secret_failure)?;
        Ok(parse_netscape(&secret.0).ok().filter(|jar| !jar.is_empty()))
    }
}

/// The headers of a request with the one `Cookie` header for `link`: what the jar gives, after
/// the value the browser sent itself. No cookie that fits leaves the headers as they are.
pub(crate) fn with_cookies(
    headers: &[(String, String)],
    jar: &[Cookie],
    link: &Url,
) -> Vec<(String, String)> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        });
    let Some(ours) = header_value(&for_link(jar, link, now)) else {
        return headers.to_vec();
    };
    let (own, mut rest): (Vec<_>, Vec<_>) = headers
        .iter()
        .cloned()
        .partition(|(name, _)| name.eq_ignore_ascii_case("cookie"));
    let mut values: Vec<String> = own.into_iter().map(|(_, value)| value).collect();
    values.push(ours);
    rest.push(("Cookie".to_owned(), values.join("; ")));
    rest
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000;

    fn line(domain: &str, sub: &str, path: &str, secure: &str, expires: &str) -> String {
        format!("{domain}\t{sub}\t{path}\t{secure}\t{expires}\tn\ttestvalue1")
    }

    fn one(text: &str) -> Cookie {
        parse_netscape(text).unwrap().remove(0)
    }

    fn cookie(domain: &str, sub: bool, path: &str) -> Cookie {
        Cookie {
            domain: domain.to_owned(),
            include_subdomains: sub,
            path: path.to_owned(),
            secure: false,
            expires: None,
            name: "n".to_owned(),
            value: "testvalue1".to_owned(),
            http_only: false,
        }
    }

    fn names<'a>(found: &[&'a Cookie]) -> Vec<&'a str> {
        found.iter().map(|c| c.domain.as_str()).collect()
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn a_line_is_read_field_by_field() {
        let cookie = one(&line(".Example.COM", "TRUE", "/dl", "true", "1798761600"));
        assert_eq!(cookie.domain, "example.com");
        assert!(cookie.include_subdomains && cookie.secure && !cookie.http_only);
        assert_eq!(
            (cookie.path.as_str(), cookie.expires),
            ("/dl", Some(1_798_761_600))
        );
        assert_eq!(
            (cookie.name.as_str(), cookie.value.as_str()),
            ("n", "testvalue1")
        );
        assert!(!format!("{cookie:?}").contains("testvalue1"));
    }

    #[test]
    fn expires_zero_is_a_session_cookie_and_an_empty_value_is_allowed() {
        let cookie = one("a.test\tFALSE\t/\tFALSE\t0\tn\t");
        assert_eq!((cookie.expires, cookie.value.as_str()), (None, ""));
    }

    #[test]
    fn http_only_comments_blank_lines_and_a_bom_are_handled() {
        let text = format!(
            "\u{feff}# Netscape HTTP Cookie File\n\n   \n  # indented comment\n#HttpOnly_.a.test\tTRUE\t/\tTRUE\t0\tn\ttestvalue1\r\n{}\n",
            line("b.test", "FALSE", "/", "FALSE", "5")
        );
        let cookies = parse_netscape(&text).unwrap();
        assert_eq!(cookies.len(), 2);
        assert!(cookies[0].http_only && !cookies[1].http_only);
        assert_eq!(cookies[0].domain, "a.test");
    }

    #[test]
    fn a_file_without_cookies_is_an_empty_list() {
        assert_eq!(parse_netscape("").unwrap(), vec![]);
        assert_eq!(parse_netscape("# only a comment\n").unwrap(), vec![]);
    }

    #[test]
    fn the_first_bad_line_is_named_ac2() {
        let bad = [
            "too\tfew\tfields",
            "a.test\tTRUE\t/\tTRUE\t0\tn\tv\textra",
            "a.test\tMAYBE\t/\tTRUE\t0\tn\tv",
            "a.test\tTRUE\tnoslash\tTRUE\t0\tn\tv",
            "a.test\tTRUE\t/\tNOPE\t0\tn\tv",
            "a.test\tTRUE\t/\tTRUE\t-5\tn\tv",
            "a.test\tTRUE\t/\tTRUE\tsoon\tn\tv",
            "a.test\tTRUE\t/\tTRUE\t99999999999999999999\tn\tv",
            "a.test\tTRUE\t/\tTRUE\t0\tbad=name\tv",
            "a.test\tTRUE\t/\tTRUE\t0\t\tv",
            "a.test\tTRUE\t/\tTRUE\t0\tn\tbad\u{7}value",
            "a.test\tTRUE\t/a\u{7}\tTRUE\t0\tn\tv",
            ".\tTRUE\t/\tTRUE\t0\tn\tv",
            "a..test\tTRUE\t/\tTRUE\t0\tn\tv",
            "a.test.\tTRUE\t/\tTRUE\t0\tn\tv",
            "a/b.test\tTRUE\t/\tTRUE\t0\tn\tv",
            "#HttpOnly_bad line",
        ];
        for entry in bad {
            let text = format!("# ok\n{entry}\n");
            assert_eq!(parse_netscape(&text), Err(LineError { line: 2 }), "{entry}");
        }
        let third = "# c\n.a.test\tTRUE\t/\tTRUE\t0\tn\tv\nbad\tline\n";
        assert_eq!(parse_netscape(third), Err(LineError { line: 3 }));
    }

    #[test]
    fn a_line_reads_back_from_to_line() {
        let text = "#HttpOnly_.a.test\tTRUE\t/x\tTRUE\t77\tn\ttestvalue1";
        assert_eq!(one(text).to_line(), text);
        let host_only = "b.test\tFALSE\t/\tFALSE\t0\tn\t";
        assert_eq!(one(host_only).to_line(), host_only);
    }

    #[test]
    fn a_domain_matches_itself_and_with_the_flag_its_subdomains_ac1() {
        let all = [
            cookie("a.com", true, "/"),
            cookie("b.com", true, "/"),
            cookie("x.a.com", false, "/"),
            cookie("a.com", false, "/"),
        ];
        let x = for_link(&all, &url("http://x.a.com/f"), NOW);
        assert_eq!(names(&x), ["a.com", "x.a.com"]);
        let host_only = for_link(&all, &url("http://a.com/f"), NOW);
        assert_eq!(names(&host_only), ["a.com", "a.com"]);
        assert!(for_link(&all, &url("http://y.a.com/"), NOW).len() == 1);
        assert!(for_link(&all, &url("http://nota.com/"), NOW).is_empty());
        assert!(for_link(&all, &url("http://a.com.evil.test/"), NOW).is_empty());
        assert!(for_link(&all, &url("http://X.A.com/"), NOW).len() == 2);
    }

    #[test]
    fn an_address_of_numbers_matches_only_itself() {
        let all = [cookie("127.0.0.1", true, "/"), cookie("::1", true, "/")];
        assert_eq!(for_link(&all, &url("http://127.0.0.1:8080/"), NOW).len(), 1);
        assert_eq!(for_link(&all, &url("http://[::1]/"), NOW).len(), 1);
        assert!(for_link(&all, &url("http://127.0.0.2/"), NOW).is_empty());
        let bracket = [cookie("[::1]", false, "/")];
        assert_eq!(for_link(&bracket, &url("http://[::1]/"), NOW).len(), 1);
        let dotted = [cookie("0.0.1", true, "/")];
        assert!(for_link(&dotted, &url("http://127.0.0.1/"), NOW).is_empty());
    }

    #[test]
    fn a_link_without_a_host_gets_nothing() {
        let all = [cookie("a.test", true, "/")];
        assert!(for_link(&all, &url("data:text/plain,x"), NOW).is_empty());
    }

    #[test]
    fn the_path_is_a_prefix_up_to_a_slash() {
        let all = [
            cookie("a.test", false, "/a"),
            cookie("a.test", false, "/d/"),
        ];
        assert_eq!(for_link(&all, &url("http://a.test/a"), NOW).len(), 1);
        assert_eq!(for_link(&all, &url("http://a.test/a/b"), NOW).len(), 1);
        assert!(for_link(&all, &url("http://a.test/ab"), NOW).is_empty());
        assert!(for_link(&all, &url("http://a.test/"), NOW).is_empty());
        assert_eq!(for_link(&all, &url("http://a.test/d/f"), NOW).len(), 1);
    }

    #[test]
    fn the_longest_path_comes_first() {
        let all = [
            cookie("a.test", false, "/"),
            cookie("a.test", false, "/deep/er"),
        ];
        let found = for_link(&all, &url("http://a.test/deep/er/f"), NOW);
        assert_eq!(found[0].path, "/deep/er");
    }

    #[test]
    fn secure_cookies_go_only_over_https() {
        let mut secure = cookie("a.test", false, "/");
        secure.secure = true;
        let all = [secure];
        assert!(for_link(&all, &url("http://a.test/"), NOW).is_empty());
        assert_eq!(for_link(&all, &url("https://a.test/"), NOW).len(), 1);
    }

    #[test]
    fn an_expired_cookie_is_left_out_and_a_session_cookie_is_kept() {
        let mut gone = cookie("a.test", false, "/");
        gone.expires = Some(NOW);
        let mut later = cookie("a.test", false, "/");
        later.expires = Some(NOW + 1);
        let session = cookie("a.test", false, "/");
        let all = [gone, later, session];
        assert_eq!(for_link(&all, &url("http://a.test/"), NOW).len(), 2);
    }

    #[test]
    fn the_header_joins_name_and_value_with_a_semicolon() {
        let (mut first, second) = (cookie("a.test", false, "/"), cookie("a.test", false, "/"));
        first.name = "sid".to_owned();
        assert_eq!(
            header_value(&[&first, &second]).as_deref(),
            Some("sid=testvalue1; n=testvalue1")
        );
        assert_eq!(header_value(&[]), None);
    }
}
