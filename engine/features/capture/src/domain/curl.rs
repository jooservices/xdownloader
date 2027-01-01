//! Pure cURL command parser for pasted bash and cmd requests (`XDWL-298`).

use std::collections::BTreeMap;
use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use serde_json::{Map, Value};
use xd_core::names::{System, legal};
use xd_core::source::Request;

use super::link::well_formed;

/// Why a pasted cURL command could not be turned into a [`Request`].
#[derive(Clone, PartialEq, Eq)]
pub enum CurlError {
    /// The text does not start with `curl`, has unclosed quotes, or has no valid URL.
    NotCurl,
    /// An option that is not supported (carries the option flag name only).
    UnknownOption(String),
    /// An option tried to read a local file (`@path` or cookie file).
    FileRefused(String),
    /// The command passes `-k` / `--insecure` and needs explicit user consent.
    NeedsConsent,
}

impl fmt::Debug for CurlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotCurl => f.write_str("NotCurl"),
            Self::UnknownOption(opt) => f
                .debug_tuple("UnknownOption")
                .field(&xd_tool_kit::hide::text(opt))
                .finish(),
            Self::FileRefused(_) => f.write_str("FileRefused(<redacted>)"),
            Self::NeedsConsent => f.write_str("NeedsConsent"),
        }
    }
}

impl fmt::Display for CurlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotCurl => f.write_str("not a curl command"),
            Self::UnknownOption(opt) => {
                write!(f, "unknown curl option: {}", xd_tool_kit::hide::text(opt))
            }
            Self::FileRefused(_) => f.write_str("reading local files is refused"),
            Self::NeedsConsent => f.write_str("insecure tls option requires consent"),
        }
    }
}

impl std::error::Error for CurlError {}

/// Parses a pasted `curl` command (bash or Windows cmd) into a [`Request`].
///
/// Nothing is executed and no local file is read.
///
/// # Errors
/// Returns [`CurlError`] if the text is not a valid `curl` command, uses an unsupported option,
/// tries to read a local file, or passes `-k` / `--insecure`.
pub fn parse(command: &str) -> Result<Request, CurlError> {
    parse_with_consent(command, false)
}

/// Parses a pasted `curl` command into a [`Request`], accepting `-k` / `--insecure` only when
/// `allow_insecure_tls` is `true`.
///
/// When `-k` / `--insecure` is present and `allow_insecure_tls` is `true`,
/// `options["curl"]["insecure_tls"]` is set to `true`.
///
/// # Errors
/// Returns [`CurlError`] if the text is not a valid `curl` command, uses an unsupported option,
/// tries to read a local file, or passes `-k` / `--insecure` while `allow_insecure_tls` is `false`.
pub fn parse_with_consent(command: &str, allow_insecure_tls: bool) -> Result<Request, CurlError> {
    let tokens = tokenize(command)?;
    let mut iter = tokens.into_iter();
    let Some(program) = iter.next() else {
        return Err(CurlError::NotCurl);
    };
    if !is_curl_command(&program) {
        return Err(CurlError::NotCurl);
    }
    let mut parser = Parser::default();
    parser.parse_all(&mut iter)?;
    parser.into_request(allow_insecure_tls)
}

fn is_curl_command(program: &str) -> bool {
    program.eq_ignore_ascii_case("curl") || program.eq_ignore_ascii_case("curl.exe")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shell {
    Bash,
    Cmd,
}

struct Scanner<'a> {
    rest: &'a str,
}

impl<'a> Scanner<'a> {
    fn new(input: &'a str) -> Self {
        Self { rest: input }
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.rest.chars().next()?;
        self.rest = &self.rest[ch.len_utf8()..];
        Some(ch)
    }

    fn strip(&mut self, prefix: &str) -> bool {
        match self.rest.strip_prefix(prefix) {
            Some(tail) => {
                self.rest = tail;
                true
            }
            None => false,
        }
    }

    fn skip_crlf(&mut self) -> bool {
        self.strip("\r\n") || self.strip("\n")
    }

    fn take_two_hex(&mut self) -> Option<u8> {
        let bytes = self.rest.as_bytes();
        let hi = hex_digit(*bytes.first()?)?;
        let lo = hex_digit(*bytes.get(1)?)?;
        self.rest = &self.rest[2..];
        Some((hi << 4) | lo)
    }
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn detect_shell(input: &str) -> Shell {
    let trimmed = input.trim_start();
    let Some(first) = trimmed.split_whitespace().next() else {
        return Shell::Bash;
    };
    if first.eq_ignore_ascii_case("curl.exe") || has_cmd_marker(trimmed) {
        Shell::Cmd
    } else {
        Shell::Bash
    }
}

fn has_cmd_marker(input: &str) -> bool {
    let mut scanner = Scanner::new(input);
    while let Some(ch) = scanner.next_char() {
        match ch {
            '\'' => skip_until_single_quote(&mut scanner),
            '"' => skip_double_quoted(&mut scanner),
            '\\' => {
                scanner.next_char();
            }
            '^' if is_cmd_escape_target(&scanner) => return true,
            _ => {}
        }
    }
    false
}

fn skip_until_single_quote(scanner: &mut Scanner<'_>) {
    while let Some(ch) = scanner.next_char() {
        if ch == '\'' {
            return;
        }
    }
}

fn skip_double_quoted(scanner: &mut Scanner<'_>) {
    while let Some(ch) = scanner.next_char() {
        if ch == '\\' {
            scanner.next_char();
        } else if ch == '"' {
            return;
        }
    }
}

fn is_cmd_escape_target(scanner: &Scanner<'_>) -> bool {
    matches!(
        scanner.rest.chars().next(),
        Some('\r' | '\n' | '"' | '&' | '|' | '<' | '>')
    )
}

fn tokenize(input: &str) -> Result<Vec<String>, CurlError> {
    match detect_shell(input) {
        Shell::Bash => tokenize_bash(input),
        Shell::Cmd => tokenize_cmd(input),
    }
}

fn flush_token(tokens: &mut Vec<String>, current: &mut String, in_token: &mut bool) {
    if *in_token {
        tokens.push(std::mem::take(current));
        *in_token = false;
    }
}

fn tokenize_bash(input: &str) -> Result<Vec<String>, CurlError> {
    let mut scanner = Scanner::new(input);
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    while let Some(ch) = scanner.next_char() {
        if ch == '\\' && (scanner.skip_crlf() || scanner.rest.is_empty()) {
            continue;
        }
        if ch.is_ascii_whitespace() {
            flush_token(&mut tokens, &mut current, &mut in_token);
            continue;
        }
        in_token = true;
        read_bash_char(ch, &mut scanner, &mut current)?;
    }
    flush_token(&mut tokens, &mut current, &mut in_token);
    Ok(tokens)
}

fn read_bash_char(ch: char, scanner: &mut Scanner<'_>, out: &mut String) -> Result<(), CurlError> {
    match ch {
        '$' if scanner.strip("'") => read_bash_ansi(scanner, out),
        '\'' => read_bash_single(scanner, out),
        '"' => read_bash_double(scanner, out),
        '\\' => {
            out.extend(scanner.next_char());
            Ok(())
        }
        _ => {
            out.push(ch);
            Ok(())
        }
    }
}

fn read_bash_single(scanner: &mut Scanner<'_>, out: &mut String) -> Result<(), CurlError> {
    while let Some(ch) = scanner.next_char() {
        if ch == '\'' {
            return Ok(());
        }
        out.push(ch);
    }
    Err(CurlError::NotCurl)
}

fn read_bash_double(scanner: &mut Scanner<'_>, out: &mut String) -> Result<(), CurlError> {
    while let Some(ch) = scanner.next_char() {
        match ch {
            '"' => return Ok(()),
            '\\' if scanner.skip_crlf() => {}
            '\\' => read_bash_double_escape(scanner, out)?,
            _ => out.push(ch),
        }
    }
    Err(CurlError::NotCurl)
}

fn read_bash_double_escape(scanner: &mut Scanner<'_>, out: &mut String) -> Result<(), CurlError> {
    let Some(next) = scanner.next_char() else {
        return Err(CurlError::NotCurl);
    };
    if !matches!(next, '"' | '\\' | '$' | '`') {
        out.push('\\');
    }
    out.push(next);
    Ok(())
}

fn read_bash_ansi(scanner: &mut Scanner<'_>, out: &mut String) -> Result<(), CurlError> {
    while let Some(ch) = scanner.next_char() {
        match ch {
            '\'' => return Ok(()),
            '\\' => read_ansi_escape(scanner, out)?,
            _ => out.push(ch),
        }
    }
    Err(CurlError::NotCurl)
}

fn read_ansi_escape(scanner: &mut Scanner<'_>, out: &mut String) -> Result<(), CurlError> {
    let Some(next) = scanner.next_char() else {
        return Err(CurlError::NotCurl);
    };
    match next {
        '\'' | '"' | '\\' => out.push(next),
        'n' => out.push('\n'),
        'r' => out.push('\r'),
        't' => out.push('\t'),
        'x' => read_ansi_hex(scanner, out),
        other => {
            out.push('\\');
            out.push(other);
        }
    }
    Ok(())
}

fn read_ansi_hex(scanner: &mut Scanner<'_>, out: &mut String) {
    if let Some(byte) = scanner.take_two_hex() {
        out.push(char::from(byte));
    } else {
        out.push_str("\\x");
    }
}

fn tokenize_cmd(input: &str) -> Result<Vec<String>, CurlError> {
    let mut scanner = Scanner::new(input);
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    while let Some(ch) = scanner.next_char() {
        if ch == '^' && (scanner.skip_crlf() || scanner.rest.is_empty()) {
            continue;
        }
        if ch.is_ascii_whitespace() {
            flush_token(&mut tokens, &mut current, &mut in_token);
            continue;
        }
        in_token = true;
        read_cmd_char(ch, &mut scanner, &mut current)?;
    }
    flush_token(&mut tokens, &mut current, &mut in_token);
    Ok(tokens)
}

fn read_cmd_char(ch: char, scanner: &mut Scanner<'_>, out: &mut String) -> Result<(), CurlError> {
    match ch {
        '"' => read_cmd_double(scanner, out),
        '^' if scanner.strip("\"") => read_cmd_caret_quoted(scanner, out),
        '^' => {
            out.extend(scanner.next_char());
            Ok(())
        }
        _ => {
            out.push(ch);
            Ok(())
        }
    }
}

fn read_cmd_double(scanner: &mut Scanner<'_>, out: &mut String) -> Result<(), CurlError> {
    while let Some(ch) = scanner.next_char() {
        match ch {
            '"' => return Ok(()),
            '\\' if scanner.strip("\"") => out.push('"'),
            '\\' if scanner.strip("\\") => out.push('\\'),
            _ => out.push(ch),
        }
    }
    Err(CurlError::NotCurl)
}

fn read_cmd_caret_quoted(scanner: &mut Scanner<'_>, out: &mut String) -> Result<(), CurlError> {
    while let Some(ch) = scanner.next_char() {
        if ch != '^' {
            out.push(ch);
            continue;
        }
        if read_cmd_caret_escape(scanner, out)? {
            return Ok(());
        }
    }
    Err(CurlError::NotCurl)
}

fn read_cmd_caret_escape(scanner: &mut Scanner<'_>, out: &mut String) -> Result<bool, CurlError> {
    if scanner.skip_crlf() {
        return Ok(false);
    }
    if scanner.strip("\"") {
        return Ok(true);
    }
    if scanner.strip("\\^\"") {
        out.push('"');
        return Ok(false);
    }
    if scanner.strip("\\^\\") {
        out.push('\\');
        return Ok(false);
    }
    let Some(next) = scanner.next_char() else {
        return Err(CurlError::NotCurl);
    };
    out.push(next);
    Ok(false)
}

#[derive(Clone, Copy)]
enum FlagOption {
    Compressed,
    Location,
    Insecure,
}

impl FlagOption {
    fn from_long(name: &str) -> Option<Self> {
        match name {
            "--compressed" => Some(Self::Compressed),
            "--location" => Some(Self::Location),
            "--insecure" => Some(Self::Insecure),
            _ => None,
        }
    }

    fn from_short(ch: char) -> Option<Self> {
        match ch {
            'L' => Some(Self::Location),
            'k' => Some(Self::Insecure),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum ValueOption {
    Method,
    Header,
    UserAgent,
    Referer,
    Cookie,
    User,
    Data,
    DataRaw,
    DataBinary,
    Output,
}

impl ValueOption {
    fn from_long(name: &str) -> Option<Self> {
        match name {
            "--request" => Some(Self::Method),
            "--header" => Some(Self::Header),
            "--user-agent" => Some(Self::UserAgent),
            "--referer" => Some(Self::Referer),
            "--cookie" => Some(Self::Cookie),
            "--user" => Some(Self::User),
            "--data" | "--data-ascii" => Some(Self::Data),
            "--data-raw" => Some(Self::DataRaw),
            "--data-binary" => Some(Self::DataBinary),
            "--output" => Some(Self::Output),
            _ => None,
        }
    }

    fn from_short(ch: char) -> Option<Self> {
        match ch {
            'X' => Some(Self::Method),
            'H' => Some(Self::Header),
            'A' => Some(Self::UserAgent),
            'e' => Some(Self::Referer),
            'b' => Some(Self::Cookie),
            'u' => Some(Self::User),
            'd' => Some(Self::Data),
            'o' => Some(Self::Output),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Parser {
    link: Option<String>,
    method: Option<String>,
    page: Option<String>,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
    compressed: bool,
    follow_redirects: bool,
    output_name: Option<String>,
    needs_consent: bool,
}

impl Parser {
    fn parse_all(&mut self, iter: &mut std::vec::IntoIter<String>) -> Result<(), CurlError> {
        let mut positional_only = false;
        while let Some(token) = iter.next() {
            if positional_only {
                self.set_link(token)?;
                continue;
            }
            if token == "--" {
                positional_only = true;
            } else if token.starts_with("--") {
                self.parse_long(&token, iter)?;
            } else if token.starts_with('-') && token.len() > 1 {
                self.parse_short(&token, iter)?;
            } else {
                self.set_link(token)?;
            }
        }
        Ok(())
    }

    fn set_link(&mut self, link: String) -> Result<(), CurlError> {
        if self.link.is_some() || !well_formed(&link) {
            return Err(CurlError::NotCurl);
        }
        self.link = Some(link);
        Ok(())
    }

    fn parse_long(
        &mut self,
        token: &str,
        iter: &mut std::vec::IntoIter<String>,
    ) -> Result<(), CurlError> {
        let (name, attached) = match token.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (token, None),
        };
        if let Some(flag) = FlagOption::from_long(name) {
            if attached.is_some() {
                return Err(CurlError::UnknownOption(name.to_owned()));
            }
            self.apply_flag(flag);
            return Ok(());
        }
        let Some(opt) = ValueOption::from_long(name) else {
            return Err(CurlError::UnknownOption(name.to_owned()));
        };
        let value = match attached {
            Some(v) => v,
            None => iter.next().ok_or(CurlError::NotCurl)?,
        };
        self.apply_value(opt, value)
    }

    fn parse_short(
        &mut self,
        token: &str,
        iter: &mut std::vec::IntoIter<String>,
    ) -> Result<(), CurlError> {
        let mut chars = token[1..].chars();
        while let Some(ch) = chars.next() {
            if let Some(flag) = FlagOption::from_short(ch) {
                self.apply_flag(flag);
                continue;
            }
            let Some(opt) = ValueOption::from_short(ch) else {
                return Err(CurlError::UnknownOption(format!("-{ch}")));
            };
            let rest = chars.as_str();
            let value = if rest.is_empty() {
                iter.next().ok_or(CurlError::NotCurl)?
            } else {
                rest.to_owned()
            };
            return self.apply_value(opt, value);
        }
        Ok(())
    }

    fn apply_flag(&mut self, flag: FlagOption) {
        match flag {
            FlagOption::Compressed => self.compressed = true,
            FlagOption::Location => self.follow_redirects = true,
            FlagOption::Insecure => self.needs_consent = true,
        }
    }

    fn apply_value(&mut self, opt: ValueOption, value: String) -> Result<(), CurlError> {
        match opt {
            ValueOption::Method => self.set_method(value),
            ValueOption::Header => self.add_header(value),
            ValueOption::UserAgent => {
                self.headers.push(("User-Agent".to_owned(), value));
                Ok(())
            }
            ValueOption::Referer => {
                self.add_referer(&value);
                Ok(())
            }
            ValueOption::Cookie => self.add_cookie(value),
            ValueOption::User => {
                self.add_basic_auth(&value);
                Ok(())
            }
            ValueOption::Data | ValueOption::DataBinary => self.add_data(value, true),
            ValueOption::DataRaw => self.add_data(value, false),
            ValueOption::Output => {
                self.set_output(&value);
                Ok(())
            }
        }
    }

    fn set_method(&mut self, value: String) -> Result<(), CurlError> {
        if value.is_empty() {
            return Err(CurlError::NotCurl);
        }
        self.method = Some(value);
        Ok(())
    }

    fn add_header(&mut self, raw: String) -> Result<(), CurlError> {
        if raw.starts_with('@') {
            return Err(CurlError::FileRefused(raw));
        }
        if let Some((name, val)) = raw.split_once(':') {
            let name = name.trim();
            if !name.is_empty() {
                let val = val.trim_start().to_owned();
                if name.eq_ignore_ascii_case("referer") {
                    self.page = Some(val.clone());
                }
                self.headers.push((name.to_owned(), val));
            }
        } else if let Some(name) = raw.strip_suffix(';') {
            let name = name.trim();
            if !name.is_empty() {
                self.headers.push((name.to_owned(), String::new()));
            }
        }
        Ok(())
    }

    fn add_referer(&mut self, raw: &str) {
        let clean = raw.strip_suffix(";auto").unwrap_or(raw);
        if !clean.is_empty() {
            self.page = Some(clean.to_owned());
            self.headers.push(("Referer".to_owned(), clean.to_owned()));
        }
    }

    fn add_cookie(&mut self, raw: String) -> Result<(), CurlError> {
        if raw.is_empty() {
            return Ok(());
        }
        if raw.starts_with('@') || !raw.contains('=') {
            return Err(CurlError::FileRefused(raw));
        }
        if let Some((_, existing)) = self
            .headers
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        {
            existing.push_str("; ");
            existing.push_str(&raw);
        } else {
            self.headers.push(("Cookie".to_owned(), raw));
        }
        Ok(())
    }

    fn add_basic_auth(&mut self, raw: &str) {
        let pair = if raw.contains(':') {
            raw.to_owned()
        } else {
            format!("{raw}:")
        };
        let encoded = STANDARD.encode(pair.as_bytes());
        self.headers
            .push(("Authorization".to_owned(), format!("Basic {encoded}")));
    }

    fn add_data(&mut self, raw: String, refuse_file: bool) -> Result<(), CurlError> {
        if refuse_file && raw.starts_with('@') {
            return Err(CurlError::FileRefused(raw));
        }
        match &mut self.body {
            Some(buf) => {
                buf.push(b'&');
                buf.extend_from_slice(raw.as_bytes());
            }
            None => {
                self.body = Some(raw.into_bytes());
            }
        }
        Ok(())
    }

    fn set_output(&mut self, raw: &str) {
        let base = match raw.rfind(['/', '\\']) {
            Some(pos) => &raw[pos + 1..],
            None => raw,
        }
        .trim();
        if !base.is_empty() && !matches!(base, "." | ".." | "-") {
            self.output_name = Some(legal(base, System::Windows));
        }
    }

    fn into_request(self, allow_insecure_tls: bool) -> Result<Request, CurlError> {
        let Some(link) = self.link else {
            return Err(CurlError::NotCurl);
        };
        if self.needs_consent && !allow_insecure_tls {
            return Err(CurlError::NeedsConsent);
        }
        let insecure_tls = self.needs_consent && allow_insecure_tls;
        let method = self.method.unwrap_or_else(|| {
            if self.body.is_some() {
                "POST".to_owned()
            } else {
                "GET".to_owned()
            }
        });
        let options = build_curl_options(
            self.compressed,
            self.follow_redirects,
            self.output_name,
            insecure_tls,
        );
        Ok(Request {
            link,
            method,
            page: self.page,
            headers: self.headers,
            body: self.body.map(Bytes::from),
            options,
            ..Request::default()
        })
    }
}

fn build_curl_options(
    compressed: bool,
    follow_redirects: bool,
    output_name: Option<String>,
    insecure_tls: bool,
) -> BTreeMap<String, Value> {
    let mut map = Map::new();
    if compressed {
        map.insert("compressed".to_owned(), Value::Bool(true));
    }
    if follow_redirects {
        map.insert("follow_redirects".to_owned(), Value::Bool(true));
    }
    if insecure_tls {
        map.insert("insecure_tls".to_owned(), Value::Bool(true));
    }
    if let Some(name) = output_name {
        map.insert("name".to_owned(), Value::String(name));
    }
    let mut options = BTreeMap::new();
    if !map.is_empty() {
        options.insert("curl".to_owned(), Value::Object(map));
    }
    options
}
