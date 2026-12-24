//! The checksum a site publishes beside a download: where to look for it and how to read it.
use url::Url;

/// Lists of checksums that are looked for in the folder of the download.
const LISTS: [&str; 3] = ["SHA256SUMS", "sha256sum.txt", "CHECKSUMS"];

/// Length of a SHA-256 sum in hexadecimal characters.
const SUM_LEN: usize = 64;

/// Places beside the download where a checksum may be published: `<file>.sha256`, then `SHA256SUMS`,
/// `sha256sum.txt` and `CHECKSUMS` in the same folder. Query and fragment of the link are dropped.
pub fn candidates(link: &Url) -> Vec<Url> {
    let Some(file) = link.path_segments().and_then(|mut parts| parts.next_back()) else {
        return Vec::new();
    };
    let own = (!file.is_empty()).then(|| format!("{file}.sha256"));
    own.iter()
        .map(String::as_str)
        .chain(LISTS)
        .filter_map(|name| link.join(name).ok())
        .collect()
}

/// The SHA-256 sum (lowercase) that `text` publishes for the file `name`, or `None` when it does not name it.
///
/// Forms read: `<sum>  name`, `<sum> *name`, `SHA256 (name) = <sum>`, and a text that is only the sum
/// (the content of `<file>.sha256`).
pub fn find(text: &str, name: &str) -> Option<String> {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.next()?;
    if lines.next().is_none() && !first.contains(char::is_whitespace) {
        return sum(first);
    }
    text.lines().find_map(|line| sum_of_line(line.trim(), name))
}

fn sum_of_line(line: &str, name: &str) -> Option<String> {
    let bsd = line
        .strip_prefix("SHA256 (")
        .and_then(|rest| rest.split_once(") = "))
        .filter(|(file, _)| same_file(file, name))
        .map(|(_, value)| value);
    let gnu = line
        .split_once(char::is_whitespace)
        .filter(|(_, file)| same_file(file.trim_start().trim_start_matches('*'), name))
        .map(|(value, _)| value);
    bsd.or(gnu).and_then(|value| sum(value.trim()))
}

fn same_file(listed: &str, name: &str) -> bool {
    listed.strip_prefix("./").unwrap_or(listed) == name
}

fn sum(value: &str) -> Option<String> {
    let valid = value.len() == SUM_LEN && value.bytes().all(|byte| byte.is_ascii_hexdigit());
    valid.then(|| value.to_ascii_lowercase())
}
