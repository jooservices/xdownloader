//! Proxy option carried on requests, bypass-list matching, and system-proxy resolution.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::{Deserialize, Serialize};
use url::Url;
use xd_core::{control::Failure, lane::Endpoint, source::Request};

/// Key in `Request::options` that holds the proxy configuration.
pub const PROXY_OPTION: &str = "proxy";

/// How a request reaches its server through a proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
    /// HTTP proxy (absolute-form for `http://`, `CONNECT` tunnel for `https://`).
    Http,
    /// HTTPS proxy (TLS to the proxy, then HTTP proxy framing).
    Https,
    /// SOCKS4 / SOCKS4a proxy.
    Socks4,
    /// SOCKS5 proxy.
    Socks5,
    /// Operating-system / environment proxy.
    System,
    /// Proxy Auto-Config script (not evaluated by `net-kit`; refused fail-closed).
    Pac,
}

/// Proxy configuration carried in `Request::options["proxy"]` or `hyper::Request` extensions.
///
/// Its `Debug` output never reveals credentials, userinfo, or PAC URLs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proxy {
    /// Proxy protocol or mode.
    #[serde(rename = "type")]
    pub kind: ProxyKind,
    /// Hostname or IP address of a fixed proxy server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Port of a fixed proxy server; defaults to the scheme's standard port when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// PAC script URL when `kind` is [`ProxyKind::Pac`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pac_url: Option<String>,
    /// Optional opaque secret reference; never logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
    /// Host / CIDR / `<local>` rules that connect directly instead of through the proxy.
    #[serde(default)]
    pub bypass: Vec<String>,
}

impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proxy")
            .field("kind", &self.kind)
            .field("host", &self.host.as_deref().map(redact_host))
            .field("port", &self.port)
            .field("has_pac_url", &self.pac_url.is_some())
            .field("has_credential", &self.credential.is_some())
            .field("bypass_len", &self.bypass.len())
            .finish()
    }
}

fn redact_host(host: &str) -> &str {
    host.rsplit('@').next().unwrap_or(host)
}

/// Reads the proxy option from `request.options`, if present.
///
/// Fails closed with `proxy.refused` when an entry is present and non-null but malformed so a
/// request never silently bypasses a configured proxy.
///
/// # Errors
/// `proxy.refused` when `request.options["proxy"]` cannot be decoded.
pub fn proxy_of(request: &Request) -> Result<Option<Proxy>, Failure> {
    let Some(value) = request.options.get(PROXY_OPTION) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    serde_json::from_value::<Proxy>(value.clone())
        .map(Some)
        .map_err(|_| Failure::new("proxy.refused"))
}

/// Effective fixed proxy protocol after resolving [`ProxyKind::System`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResolvedKind {
    Http,
    Https,
    Socks4,
    Socks5,
}

/// Concrete proxy endpoint to connect to for one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedProxy {
    pub(crate) kind: ResolvedKind,
    pub(crate) endpoint: Endpoint,
}

/// Resolves `proxy` for a request to `(scheme, host, port)`.
///
/// Returns `Ok(None)` when the request should connect directly (bypassed or no system proxy).
pub(crate) fn resolve(
    proxy: &Proxy,
    scheme: &str,
    host: &str,
    port: u16,
) -> Result<Option<ResolvedProxy>, Failure> {
    resolve_with_env(proxy, scheme, host, port, &|name| std::env::var(name).ok())
}

/// Like [`resolve`], reading environment variables from `env` for deterministic testing.
pub(crate) fn resolve_with_env(
    proxy: &Proxy,
    scheme: &str,
    host: &str,
    port: u16,
    env: &impl Fn(&str) -> Option<String>,
) -> Result<Option<ResolvedProxy>, Failure> {
    match proxy.kind {
        ProxyKind::Pac => Err(Failure::new("proxy.refused")),
        ProxyKind::System => resolve_system(proxy, scheme, host, port, env),
        fixed => resolve_fixed(fixed, proxy, scheme, host, port),
    }
}

fn resolve_fixed(
    kind: ProxyKind,
    proxy: &Proxy,
    scheme: &str,
    host: &str,
    port: u16,
) -> Result<Option<ResolvedProxy>, Failure> {
    if proxy.credential.is_some() {
        return Err(Failure::new("proxy.sign_in"));
    }
    let resolved_kind = fixed_kind(kind)?;
    let proxy_host = clean_proxy_host(proxy.host.as_deref())?;
    let proxy_port = match proxy.port {
        Some(0) => return Err(Failure::new("proxy.refused")),
        Some(value) => value,
        None => default_port(resolved_kind),
    };
    if is_bypassed(scheme, host, port, &proxy.bypass) {
        return Ok(None);
    }
    Ok(Some(ResolvedProxy {
        kind: resolved_kind,
        endpoint: Endpoint {
            host: proxy_host,
            port: proxy_port,
        },
    }))
}

fn fixed_kind(kind: ProxyKind) -> Result<ResolvedKind, Failure> {
    match kind {
        ProxyKind::Http => Ok(ResolvedKind::Http),
        ProxyKind::Https => Ok(ResolvedKind::Https),
        ProxyKind::Socks4 => Ok(ResolvedKind::Socks4),
        ProxyKind::Socks5 => Ok(ResolvedKind::Socks5),
        ProxyKind::System | ProxyKind::Pac => Err(Failure::new("proxy.refused")),
    }
}

fn clean_proxy_host(raw: Option<&str>) -> Result<String, Failure> {
    let host = raw.map(str::trim).unwrap_or_default();
    if host.is_empty() {
        return Err(Failure::new("proxy.refused"));
    }
    if host.contains('@') {
        return Err(Failure::new("proxy.sign_in"));
    }
    let stripped = strip_brackets(host);
    let bad = stripped.is_empty()
        || stripped
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '?' | '#'));
    if bad {
        return Err(Failure::new("proxy.refused"));
    }
    Ok(stripped.to_owned())
}

const fn default_port(kind: ResolvedKind) -> u16 {
    match kind {
        ResolvedKind::Http => 80,
        ResolvedKind::Https => 443,
        ResolvedKind::Socks4 | ResolvedKind::Socks5 => 1080,
    }
}

fn resolve_system(
    proxy: &Proxy,
    scheme: &str,
    host: &str,
    port: u16,
    env: &impl Fn(&str) -> Option<String>,
) -> Result<Option<ResolvedProxy>, Failure> {
    if is_bypassed(scheme, host, port, &proxy.bypass) {
        return Ok(None);
    }
    let no_proxy = env_var(env, &["no_proxy", "NO_PROXY"]);
    if let Some(list) = no_proxy {
        let rules: Vec<String> = list.split(',').map(str::to_owned).collect();
        if matches_any(scheme, host, port, &rules, true) {
            return Ok(None);
        }
    }
    let keys: &[&str] = if scheme.eq_ignore_ascii_case("https") {
        &["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"]
    } else {
        &["http_proxy", "HTTP_PROXY", "all_proxy", "ALL_PROXY"]
    };
    let Some(raw) = env_var(env, keys) else {
        return Ok(None);
    };
    parse_system_proxy(&raw).map(Some)
}

fn env_var(env: &impl Fn(&str) -> Option<String>, names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|name| env(name))
        .map(|val| val.trim().to_owned())
        .filter(|val| !val.is_empty())
}

fn parse_system_proxy(raw: &str) -> Result<ResolvedProxy, Failure> {
    let candidate = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("http://{raw}")
    };
    let url = Url::parse(&candidate).map_err(|_| Failure::new("proxy.system_unreadable"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Failure::new("proxy.sign_in"));
    }
    let kind = match url.scheme() {
        "http" => ResolvedKind::Http,
        "https" => ResolvedKind::Https,
        "socks4" | "socks4a" => ResolvedKind::Socks4,
        "socks5" | "socks5h" => ResolvedKind::Socks5,
        _ => return Err(Failure::new("proxy.system_unreadable")),
    };
    let host = url
        .host_str()
        .map(strip_brackets)
        .filter(|h| !h.is_empty())
        .ok_or_else(|| Failure::new("proxy.system_unreadable"))?;
    let port = match url.port() {
        Some(0) => return Err(Failure::new("proxy.system_unreadable")),
        Some(p) => p,
        None => default_port(kind),
    };
    Ok(ResolvedProxy {
        kind,
        endpoint: Endpoint {
            host: host.to_owned(),
            port,
        },
    })
}

/// Whether a target `(scheme, host, port)` matches any rule in `bypass`.
///
/// Supports exact hostnames, case-insensitive suffix rules (`.example.com`, `*.example.com`),
/// optional `scheme://` and `:port` qualifiers, IPv4/IPv6 addresses and CIDRs, `*`, and `<local>`.
#[must_use]
pub fn is_bypassed(scheme: &str, host: &str, port: u16, bypass: &[String]) -> bool {
    matches_any(scheme, host, port, bypass, false)
}

fn matches_any(
    scheme: &str,
    host: &str,
    port: u16,
    rules: &[String],
    bare_matches_subdomains: bool,
) -> bool {
    let target_host = normalize_host(host);
    rules
        .iter()
        .any(|rule| rule_matches(rule, scheme, &target_host, port, bare_matches_subdomains))
}

fn rule_matches(
    raw: &str,
    scheme: &str,
    target_host: &str,
    target_port: u16,
    bare_matches_subdomains: bool,
) -> bool {
    let rule = raw.trim();
    if rule.is_empty() {
        return false;
    }
    if rule == "*" {
        return true;
    }
    if rule.eq_ignore_ascii_case("<local>") {
        return is_local_host(target_host);
    }
    let (rule_scheme, rest) = split_scheme(rule);
    if let Some(wanted) = rule_scheme
        && !wanted.eq_ignore_ascii_case(scheme)
    {
        return false;
    }
    if rest.contains('/') {
        return match_cidr(rest, target_host);
    }
    let (pattern_host, pattern_port) = split_host_port(rest);
    if let Some(wanted_port) = pattern_port
        && wanted_port != target_port
    {
        return false;
    }
    match_host(pattern_host, target_host, bare_matches_subdomains)
}

fn is_local_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return ip.is_loopback();
    }
    !host.contains('.')
}

fn split_scheme(rule: &str) -> (Option<&str>, &str) {
    match rule.split_once("://") {
        Some((scheme, rest)) => (Some(scheme), rest.trim_end_matches('/')),
        None => (None, rule),
    }
}

fn split_host_port(rest: &str) -> (&str, Option<u16>) {
    if let Some(after_open) = rest.strip_prefix('[') {
        if let Some((host, tail)) = after_open.split_once(']') {
            let port = tail.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
            return (host, port);
        }
        return (rest, None);
    }
    if let Some((host, port_text)) = rest.rsplit_once(':')
        && !host.contains(':')
        && let Ok(port) = port_text.parse::<u16>()
    {
        return (host, Some(port));
    }
    (rest, None)
}

fn match_host(pattern: &str, target: &str, bare_matches_subdomains: bool) -> bool {
    let pattern = pattern.trim_end_matches('.');
    if pattern.is_empty() {
        return false;
    }
    if let (Ok(p_ip), Ok(t_ip)) = (pattern.parse::<IpAddr>(), target.parse::<IpAddr>()) {
        return p_ip == t_ip;
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        return ends_with_label(target, suffix);
    }
    if let Some(suffix) = pattern.strip_prefix('.') {
        return target.eq_ignore_ascii_case(suffix) || ends_with_label(target, suffix);
    }
    if target.eq_ignore_ascii_case(pattern) {
        return true;
    }
    bare_matches_subdomains && ends_with_label(target, pattern)
}

fn ends_with_label(target: &str, suffix: &str) -> bool {
    if suffix.is_empty() || target.len() <= suffix.len() {
        return false;
    }
    let split = target.len() - suffix.len();
    target.as_bytes()[split - 1] == b'.' && target[split..].eq_ignore_ascii_case(suffix)
}

fn match_cidr(cidr: &str, target_host: &str) -> bool {
    let Some((net_text, prefix_text)) = cidr.split_once('/') else {
        return false;
    };
    let Ok(prefix) = prefix_text.parse::<u32>() else {
        return false;
    };
    let Ok(net) = strip_brackets(net_text).parse::<IpAddr>() else {
        return false;
    };
    let Ok(target) = target_host.parse::<IpAddr>() else {
        return false;
    };
    match (net, target) {
        (IpAddr::V4(n), IpAddr::V4(t)) => ipv4_in_cidr(n, t, prefix),
        (IpAddr::V6(n), IpAddr::V6(t)) => ipv6_in_cidr(n, t, prefix),
        _ => false,
    }
}

fn ipv4_in_cidr(net: Ipv4Addr, target: Ipv4Addr, prefix: u32) -> bool {
    if prefix > 32 {
        return false;
    }
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    };
    (u32::from(net) & mask) == (u32::from(target) & mask)
}

fn ipv6_in_cidr(net: Ipv6Addr, target: Ipv6Addr, prefix: u32) -> bool {
    if prefix > 128 {
        return false;
    }
    let mask = if prefix == 0 {
        0
    } else {
        u128::MAX << (128 - prefix)
    };
    (u128::from(net) & mask) == (u128::from(target) & mask)
}

fn strip_brackets(host: &str) -> &str {
    host.trim_start_matches('[').trim_end_matches(']')
}

fn normalize_host(host: &str) -> String {
    strip_brackets(host.trim())
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    fn fixed(kind: ProxyKind, host: &str, port: Option<u16>, bypass: &[&str]) -> Proxy {
        Proxy {
            kind,
            host: Some(host.to_owned()),
            port,
            pac_url: None,
            credential: None,
            bypass: bypass.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn debug_never_reveals_credentials_userinfo_or_pac_url() {
        let proxy = Proxy {
            kind: ProxyKind::Http,
            host: Some("alice:topsecret@proxy.example".into()),
            port: Some(8080),
            pac_url: Some("https://bob:pacsecret@proxy.example/rules.pac".into()),
            credential: Some("vault_cred_secret".into()),
            bypass: vec!["localhost".into()],
        };
        let shown = format!("{proxy:?}");
        assert!(!shown.contains("alice"), "{shown}");
        assert!(!shown.contains("topsecret"), "{shown}");
        assert!(!shown.contains("pacsecret"), "{shown}");
        assert!(!shown.contains("vault_cred_secret"), "{shown}");
        assert!(shown.contains("proxy.example"), "{shown}");
    }

    #[test]
    fn proxy_of_reads_option_and_fails_closed_when_malformed() {
        let empty = Request::default();
        assert_eq!(proxy_of(&empty), Ok(None));

        let mut null_opt = Request::default();
        null_opt
            .options
            .insert(PROXY_OPTION.into(), serde_json::Value::Null);
        assert_eq!(proxy_of(&null_opt), Ok(None));

        let mut good = Request::default();
        good.options.insert(
            PROXY_OPTION.into(),
            json!({"type": "http", "host": "127.0.0.1", "port": 8080, "bypass": []}),
        );
        let parsed = proxy_of(&good).unwrap().unwrap();
        assert_eq!(parsed.kind, ProxyKind::Http);
        assert_eq!(parsed.host.as_deref(), Some("127.0.0.1"));
        assert_eq!(parsed.port, Some(8080));

        let mut bad = Request::default();
        bad.options
            .insert(PROXY_OPTION.into(), json!({"type": "bogus"}));
        assert_eq!(proxy_of(&bad), Err(Failure::new("proxy.refused")));
    }

    #[test]
    fn bypass_rules_cover_hosts_wildcards_ports_schemes_local_and_cidrs() {
        let rules: Vec<String> = [
            "",
            "  ",
            "exact.test",
            "*.sub.test",
            ".dot.test",
            "http://only-http.test:8080",
            "[::1]:9000",
            "10.0.0.0/8",
            "fc00::/7",
            "<local>",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        let cases = [
            ("https", "EXACT.TEST.", 443, true),
            ("https", "a.exact.test", 443, false),
            ("https", "a.sub.test", 443, true),
            ("https", "a.b.sub.test", 443, true),
            ("https", "sub.test", 443, false),
            ("https", "badsub.test", 443, false),
            ("https", "dot.test", 443, true),
            ("https", "x.dot.test", 443, true),
            ("https", "baddot.test", 443, false),
            ("http", "only-http.test", 8080, true),
            ("https", "only-http.test", 8080, false),
            ("http", "only-http.test", 80, false),
            ("http", "::1", 9000, true),
            ("http", "0:0:0:0:0:0:0:1", 9000, true),
            ("http", "10.1.2.3", 80, true),
            ("http", "fd12::1", 80, true),
            ("http", "intranet", 80, true),
            ("http", "localhost", 80, true),
            ("http", "127.0.0.1", 80, true),
            ("https", "public.example", 443, false),
        ];
        for (scheme, host, port, want) in cases {
            assert_eq!(is_bypassed(scheme, host, port, &rules), want, "{host}");
        }

        let single_cases = [
            ("http", "10.1.2.3", 80, "192.168.0.0/16", false),
            ("https", "anything.example", 443, "*", true),
            ("https", "10.0.0.1", 443, "10.0.0.0/99", false),
            ("https", "::1", 443, "::1/200", false),
            ("https", "1.2.3.4", 443, "0.0.0.0/0", true),
            ("https", "2001:db8::1", 443, "::/0", true),
        ];
        for (scheme, host, port, rule, want) in single_cases {
            assert_eq!(
                is_bypassed(scheme, host, port, &[rule.to_owned()]),
                want,
                "{rule}"
            );
        }
    }

    #[test]
    fn resolve_fixed_validates_defaults_credentials_and_bypass() {
        let env = env_of(&[]);
        let p = fixed(ProxyKind::Http, "proxy.test", None, &["skip.test"]);
        assert_eq!(
            resolve_with_env(&p, "http", "file.test", 80, &env),
            Ok(Some(ResolvedProxy {
                kind: ResolvedKind::Http,
                endpoint: Endpoint {
                    host: "proxy.test".into(),
                    port: 80,
                },
            }))
        );
        assert_eq!(
            resolve_with_env(&p, "http", "skip.test", 80, &env),
            Ok(None)
        );
        let https = fixed(ProxyKind::Https, "proxy.test", None, &[]);
        assert_eq!(
            resolve_with_env(&https, "https", "file.test", 443, &env)
                .unwrap()
                .unwrap()
                .endpoint
                .port,
            443
        );
        let socks = fixed(ProxyKind::Socks5, "[::1]", None, &[]);
        assert_eq!(
            resolve_with_env(&socks, "https", "file.test", 443, &env),
            Ok(Some(ResolvedProxy {
                kind: ResolvedKind::Socks5,
                endpoint: Endpoint {
                    host: "::1".into(),
                    port: 1080,
                },
            }))
        );
    }

    #[test]
    fn resolve_fixed_refuses_credentials_bad_hosts_ports_and_pac() {
        let env = env_of(&[]);
        let mut with_cred = fixed(ProxyKind::Http, "proxy.test", Some(8080), &[]);
        with_cred.credential = Some("secret_id".into());
        let pac = Proxy {
            kind: ProxyKind::Pac,
            host: None,
            port: None,
            pac_url: Some("https://proxy.test/rules.pac".into()),
            credential: None,
            bypass: vec![],
        };
        let cases = [
            (with_cred, "proxy.sign_in"),
            (
                fixed(ProxyKind::Http, "user:pw@proxy.test", Some(8080), &[]),
                "proxy.sign_in",
            ),
            (
                fixed(ProxyKind::Http, "proxy.test", Some(0), &[]),
                "proxy.refused",
            ),
            (
                fixed(ProxyKind::Http, "   ", Some(8080), &[]),
                "proxy.refused",
            ),
            (
                fixed(ProxyKind::Http, "proxy.test/path", Some(8080), &[]),
                "proxy.refused",
            ),
            (pac, "proxy.refused"),
        ];
        for (proxy, code) in cases {
            assert_eq!(
                resolve_with_env(&proxy, "http", "a.test", 80, &env),
                Err(Failure::new(code))
            );
        }
    }

    #[test]
    fn resolve_system_uses_env_respects_no_proxy_and_blocks_creds() {
        let sys = Proxy {
            kind: ProxyKind::System,
            host: None,
            port: None,
            pac_url: None,
            credential: None,
            bypass: vec!["manual-skip.test".into()],
        };
        let env = env_of(&[
            ("HTTP_PROXY", "127.0.0.1:8080"),
            ("HTTPS_PROXY", "socks5h://proxy.test:1080"),
            ("NO_PROXY", "example.com, 127.0.0.1"),
        ]);
        assert_eq!(
            resolve_with_env(&sys, "http", "target.test", 80, &env),
            Ok(Some(ResolvedProxy {
                kind: ResolvedKind::Http,
                endpoint: Endpoint {
                    host: "127.0.0.1".into(),
                    port: 8080,
                },
            }))
        );
        assert_eq!(
            resolve_with_env(&sys, "https", "target.test", 443, &env),
            Ok(Some(ResolvedProxy {
                kind: ResolvedKind::Socks5,
                endpoint: Endpoint {
                    host: "proxy.test".into(),
                    port: 1080,
                },
            }))
        );
        assert_eq!(
            resolve_with_env(&sys, "http", "sub.example.com", 80, &env),
            Ok(None)
        );
        assert_eq!(
            resolve_with_env(&sys, "http", "manual-skip.test", 80, &env),
            Ok(None)
        );

        let creds_env = env_of(&[("HTTP_PROXY", "http://user:pw@proxy.test:8080")]);
        assert_eq!(
            resolve_with_env(&sys, "http", "target.test", 80, &creds_env),
            Err(Failure::new("proxy.sign_in"))
        );

        let bad_scheme = env_of(&[("ALL_PROXY", "ftp://proxy.test:21")]);
        assert_eq!(
            resolve_with_env(&sys, "http", "target.test", 80, &bad_scheme),
            Err(Failure::new("proxy.system_unreadable"))
        );

        let empty_env = env_of(&[("HTTP_PROXY", "   ")]);
        assert_eq!(
            resolve_with_env(&sys, "http", "target.test", 80, &empty_env),
            Ok(None)
        );

        let req = Request {
            options: BTreeMap::new(),
            ..Request::default()
        };
        assert_eq!(proxy_of(&req), Ok(None));
    }
}
