//! The log: JSON lines in `logs/`, 10 files of 10 MB, with no secret in them.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde_json::{Map, Value, json};

/// How many files are kept.
pub const FILES: usize = 10;
/// How many bytes a file may hold.
pub const FILE_BYTES: u64 = 10 * 1_000_000;

/// Writes lines to `engine.log`; the older ones are `engine.1.log` to `engine.9.log`.
pub struct Log {
    dir: PathBuf,
    max: u64,
    open: Mutex<Open>,
}

struct Open {
    file: File,
    size: u64,
}

fn name(dir: &Path, index: usize) -> PathBuf {
    if index == 0 {
        dir.join("engine.log")
    } else {
        dir.join(format!("engine.{index}.log"))
    }
}

fn append(path: &Path) -> io::Result<Open> {
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    let size = file.metadata()?.len();
    Ok(Open { file, size })
}

impl Log {
    /// Opens `engine.log` in `dir`, which is created when it is missing.
    ///
    /// # Errors
    /// The folder or the file cannot be made.
    pub fn open(dir: &Path) -> io::Result<Self> {
        Self::with_limit(dir, FILE_BYTES)
    }

    /// Like [`Log::open`] with another size for a file.
    ///
    /// # Errors
    /// The folder or the file cannot be made.
    pub fn with_limit(dir: &Path, max: u64) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let open = append(&name(dir, 0))?;
        Ok(Self {
            dir: dir.to_path_buf(),
            max,
            open: Mutex::new(open),
        })
    }

    /// Writes one line: time, level, message and the given values. Links inside are cut down to
    /// scheme and host, so no password, path or query reaches the disk.
    pub fn write(&self, level: &str, message: &str, values: &[(&str, &str)]) {
        let mut line = Map::new();
        line.insert("level".into(), json!(level));
        line.insert("message".into(), json!(scrub(message)));
        for (key, text) in values {
            line.insert((*key).into(), json!(scrub(text)));
        }
        let text = format!("{}\n", Value::Object(line));
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if open.size + text.len() as u64 > self.max {
            self.rotate(&mut open);
        }
        let written = open
            .file
            .write_all(text.as_bytes())
            .map_or(0, |()| text.len() as u64);
        open.size += written;
    }

    // A rotation that fails keeps writing to the file that is open: a log never stops the engine.
    fn rotate(&self, open: &mut Open) {
        let _ = fs::remove_file(name(&self.dir, FILES - 1));
        for index in (0..FILES - 1).rev() {
            let _ = fs::rename(name(&self.dir, index), name(&self.dir, index + 1));
        }
        let _ = append(&name(&self.dir, 0)).map(|fresh| *open = fresh);
    }
}

/// Cuts every link in `text` down to `scheme://host`.
#[must_use]
pub fn scrub(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let tail = &rest[at + 3..];
        let end = tail
            .find(|c: char| c.is_whitespace() || "\"'<>".contains(c))
            .unwrap_or(tail.len());
        let (link, after) = tail.split_at(end);
        out.push_str(&rest[..at + 3]);
        out.push_str(host(link));
        rest = after;
    }
    out.push_str(rest);
    out
}

// The part of a link after `scheme://`, without user, password, path, query and fragment.
fn host(link: &str) -> &str {
    let authority = link.find(['/', '?', '#']).map_or(link, |i| &link[..i]);
    authority.rsplit('@').next().unwrap_or(authority)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_keeps_only_scheme_and_host() {
        let all = [
            ("https://joe:PW@a.com/f?token=TOKEN", "https://a.com"),
            ("go https://a.com:8080#x now", "go https://a.com:8080 now"),
            ("a://b/c and \"c://d?e\"", "a://b and \"c://d\""),
            ("no link", "no link"),
            ("https://u@h.org", "https://h.org"),
        ];
        for (input, expected) in all {
            assert_eq!(scrub(input), expected);
        }
    }

    fn lines(dir: &Path, index: usize) -> Vec<Value> {
        fs::read_to_string(name(dir, index))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn a_line_is_json_without_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let log = Log::open(&dir.path().join("logs")).unwrap();
        log.write(
            "info",
            "start https://joe:PW@a.com/f?token=TOKEN",
            &[("url", "https://joe:PW@a.com/f?token=TOKEN")],
        );
        let all = lines(&dir.path().join("logs"), 0);
        assert_eq!(all[0]["level"], "info");
        assert_eq!(all[0]["url"], "https://a.com");
        let text = fs::read_to_string(name(&dir.path().join("logs"), 0)).unwrap();
        assert!(!text.contains("PW") && !text.contains("TOKEN"));
    }

    #[test]
    fn it_goes_on_in_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        Log::open(dir.path()).unwrap().write("info", "one", &[]);
        Log::open(dir.path()).unwrap().write("info", "two", &[]);
        assert_eq!(lines(dir.path(), 0).len(), 2);
    }

    #[test]
    fn ten_files_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let log = Log::with_limit(dir.path(), 60).unwrap();
        for n in 0..40 {
            log.write("info", &format!("line {n}"), &[]);
        }
        for index in 0..FILES {
            assert!(name(dir.path(), index).exists(), "file {index}");
        }
        assert!(!name(dir.path(), FILES).exists());
        assert_eq!(lines(dir.path(), 0).last().unwrap()["message"], "line 39");
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, "x").unwrap();
        assert!(Log::open(&file.join("logs")).is_err());
    }
}
