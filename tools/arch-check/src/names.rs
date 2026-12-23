//! Rule of E0.2.2: the core must not contain the name of any module.

use std::fs;
use std::path::{Path, PathBuf};

/// Folders of `engine/` whose children are modules.
const GROUPS: [&str; 4] = ["sources", "lanes", "steps", "features"];

/// Module names that are ordinary words, each with the reason it may appear in the core.
pub const EXCEPTIONS: [(&str, &str); 5] = [
    ("direct", "ordinary word: a direct value, not the lane"),
    ("run", "ordinary word: to run, not the step"),
    ("library", "ordinary word: a code library, not the feature"),
    ("media", "ordinary word: a kind of media, not the feature"),
    ("access", "ordinary word: to access, not the feature"),
];

/// Folder names under sources, lanes, steps and features, without the ordinary words.
pub fn module_names(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = GROUPS
        .iter()
        .flat_map(|group| subfolders(&root.join("engine").join(group)))
        .filter(|name| !EXCEPTIONS.iter().any(|(word, _)| word == name))
        .collect();
    names.sort();
    names.dedup();
    names
}

fn subfolders(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

/// Line and name of every identifier that contains a module name (case does not matter).
/// Comments and text literals are skipped.
pub fn mentions(source: &str, names: &[String]) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let mut cursor = Cursor::new(source);
    while let Some((line, identifier)) = cursor.next_identifier() {
        let lower = identifier.to_lowercase();
        for name in names {
            if lower.contains(&name.to_lowercase()) {
                found.push((line, name.clone()));
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Every mention in the .rs files below `engine/core`, as `path:line name` with the path
/// relative to `engine/core`.
pub fn check_core(root: &Path) -> Vec<String> {
    let names = module_names(root);
    let core = root.join("engine").join("core");
    let mut report = Vec::new();
    for file in rust_files(&core) {
        let source = fs::read_to_string(&file).unwrap_or_default();
        let shown = crate::slashed(file.strip_prefix(&core).unwrap_or(&file));
        for (line, name) in mentions(&source, &names) {
            report.push(format!("{shown}:{line} {name}"));
        }
    }
    report
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    files.sort();
    files
}

/// A reader of Rust source that hands out identifiers only.
struct Cursor {
    chars: Vec<char>,
    pos: usize,
    line: usize,
}

impl Cursor {
    fn new(source: &str) -> Self {
        Self {
            chars: source.chars().collect(),
            pos: 0,
            line: 1,
        }
    }

    fn at(&self, offset: usize) -> char {
        self.chars.get(self.pos + offset).copied().unwrap_or('\0')
    }

    fn bump(&mut self) {
        if self.at(0) == '\n' {
            self.line += 1;
        }
        self.pos += 1;
    }

    fn next_identifier(&mut self) -> Option<(usize, String)> {
        while self.pos < self.chars.len() {
            let (c, next) = (self.at(0), self.at(1));
            if c == '/' && next == '/' {
                self.skip_line_comment();
            } else if c == '/' && next == '*' {
                self.skip_block_comment();
            } else if c == '"' {
                self.skip_string();
            } else if c == '\'' {
                self.skip_quote();
            } else if c.is_ascii_digit() {
                self.skip_number();
            } else if is_start(c) {
                if let Some(found) = self.word() {
                    return Some(found);
                }
            } else {
                self.bump();
            }
        }
        None
    }

    fn skip_line_comment(&mut self) {
        while self.pos < self.chars.len() && self.at(0) != '\n' {
            self.bump();
        }
    }

    /// Block comments nest in Rust.
    fn skip_block_comment(&mut self) {
        let mut depth = 0;
        while self.pos < self.chars.len() {
            if self.at(0) == '/' && self.at(1) == '*' {
                depth += 1;
                self.bump();
            } else if self.at(0) == '*' && self.at(1) == '/' {
                depth -= 1;
                self.bump();
            }
            self.bump();
            if depth == 0 {
                return;
            }
        }
    }

    /// Skips from the opening quote to the closing one.
    fn skip_string(&mut self) {
        self.bump();
        while self.pos < self.chars.len() && self.at(0) != '"' {
            if self.at(0) == '\\' {
                self.bump();
            }
            self.bump();
        }
        self.bump();
    }

    /// A quote starts a character literal, or a lifetime that has no closing quote.
    fn skip_quote(&mut self) {
        let is_char = self.at(1) == '\\' || self.at(2) == '\'';
        self.bump();
        if !is_char {
            return;
        }
        while self.pos < self.chars.len() && self.at(0) != '\'' {
            if self.at(0) == '\\' {
                self.bump();
            }
            self.bump();
        }
        self.bump();
    }

    /// 0xff, 1_000u64 and 1e5 hold letters that are not identifiers.
    fn skip_number(&mut self) {
        while self.at(0).is_ascii_alphanumeric() || self.at(0) == '_' {
            self.bump();
        }
    }

    /// Reads a word. A prefix such as r, b or br can open a text literal, which is skipped
    /// (None); `r#name` is a raw identifier.
    fn word(&mut self) -> Option<(usize, String)> {
        let line = self.line;
        let mut word = String::new();
        while is_part(self.at(0)) {
            word.push(self.at(0));
            self.bump();
        }
        let prefix = matches!(word.as_str(), "r" | "br" | "cr");
        if matches!(word.as_str(), "b" | "c") && self.at(0) == '"' {
            self.skip_string();
            None
        } else if matches!(word.as_str(), "b") && self.at(0) == '\'' {
            self.skip_quote();
            None
        } else if prefix && self.at(0) == '#' && is_start(self.at(1)) {
            self.bump();
            self.word()
        } else if prefix && matches!(self.at(0), '#' | '"') {
            self.skip_raw_string();
            None
        } else {
            Some((line, word))
        }
    }

    fn skip_raw_string(&mut self) {
        let mut hashes = 0;
        while self.at(0) == '#' {
            hashes += 1;
            self.bump();
        }
        self.bump();
        while self.pos < self.chars.len() && !self.closes_raw(hashes) {
            self.bump();
        }
        for _ in 0..=hashes {
            self.bump();
        }
    }

    fn closes_raw(&self, hashes: usize) -> bool {
        self.at(0) == '"' && (1..=hashes).all(|i| self.at(i) == '#')
    }
}

fn is_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_part(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| (*n).to_string()).collect()
    }

    fn lines(source: &str, list: &[&str]) -> Vec<(usize, String)> {
        mentions(source, &names(list))
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xd-names-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_identifier_is_reported_with_its_line_ac1() {
        let found = lines("fn a() {}\nfn start_torrent() {}\n", &["torrent"]);
        assert_eq!(found, vec![(2, "torrent".to_string())]);
    }

    #[test]
    fn test_case_does_not_matter() {
        assert_eq!(lines("struct TorrentList;", &["torrent"]).len(), 1);
    }

    #[test]
    fn test_two_names_in_one_identifier_and_duplicates() {
        let found = lines("let hls_dash = hls_dash;", &["hls", "dash"]);
        assert_eq!(found.len(), 2);
        assert_eq!(lines("fn ftp(ftp: ftp) {}", &["ftp"]).len(), 1);
    }

    #[test]
    fn test_no_names_no_findings() {
        assert!(lines("fn torrent() {}", &[]).is_empty());
        assert!(lines("fn other() {}", &["torrent"]).is_empty());
    }

    #[test]
    fn test_comments_are_skipped_ac2() {
        let source = "// torrent\n/// torrent\n/* torrent */ fn a() {}\n//! torrent";
        assert!(lines(source, &["torrent"]).is_empty());
    }

    #[test]
    fn test_nested_block_comment_and_line_count() {
        let source = "/* a /* torrent */\ntorrent */\nfn torrent() {}";
        assert_eq!(
            lines(source, &["torrent"]),
            vec![(3, "torrent".to_string())]
        );
    }

    #[test]
    fn test_slash_and_star_inside_a_block_comment_do_not_end_it() {
        let source = "/* a / b * c torrent */ fn torrent() {}";
        assert_eq!(lines(source, &["torrent"]).len(), 1);
    }

    #[test]
    fn test_unterminated_block_comment_ends_at_the_end() {
        assert!(lines("/* torrent", &["torrent"]).is_empty());
    }

    #[test]
    fn test_slash_alone_is_not_a_comment() {
        assert_eq!(lines("a / torrent * b", &["torrent"]).len(), 1);
        assert_eq!(lines("a * torrent", &["torrent"]).len(), 1);
    }

    #[test]
    fn test_text_literals_are_skipped() {
        let source = r##"let a = "torrent \" torrent"; let b = b"torrent"; let c = c"torrent";
let d = r"torrent"; let e = r#"a "torrent" b"#; let f = br#"torrent"#; let g = cr"torrent";"##;
        assert!(lines(source, &["torrent"]).is_empty());
    }

    #[test]
    fn test_raw_string_with_hashes_inside_and_lines() {
        let source = "let a = r##\"x \"# torrent\n\"##;\nfn torrent() {}";
        assert_eq!(
            lines(source, &["torrent"]),
            vec![(3, "torrent".to_string())]
        );
    }

    #[test]
    fn test_unterminated_text_ends_at_the_end() {
        assert!(lines("let a = \"torrent", &["torrent"]).is_empty());
        assert!(lines("let a = r#\"torrent", &["torrent"]).is_empty());
    }

    #[test]
    fn test_raw_identifier_is_an_identifier() {
        assert_eq!(lines("let r#torrent = 1;", &["torrent"]).len(), 1);
    }

    #[test]
    fn test_prefix_letters_alone_are_identifiers() {
        assert_eq!(lines("let b = r + c;", &["b"]).len(), 1);
        assert_eq!(lines("let brr = 1;", &["brr"]).len(), 1);
    }

    #[test]
    fn test_characters_and_lifetimes() {
        let source = "let a = 'x'; let b = '\\''; let c = b'z'; let d = '\\n';";
        assert!(lines(source, &["x", "z", "n"]).is_empty());
        let source = "fn f<'torrent>(a: &'torrent str) {}";
        assert_eq!(lines(source, &["torrent"]).len(), 1);
    }

    #[test]
    fn test_unterminated_character_ends_at_the_end() {
        assert!(lines("let a = '\\", &["torrent"]).is_empty());
    }

    #[test]
    fn test_numbers_are_not_identifiers() {
        let source = "let a = 0xff + 1_000u64 + 1e5; let b = torrent;";
        let found = lines(source, &["xff", "u64", "e5", "torrent"]);
        assert_eq!(found, vec![(1, "torrent".to_string())]);
    }

    #[test]
    fn test_module_names_skip_exceptions_and_repeat() {
        let root = scratch("modules");
        for dir in [
            "sources/http",
            "sources/torrent",
            "sources/satellite",
            "lanes/satellite",
            "lanes/direct",
            "steps/run",
            "features/library",
            "features/media",
            "features/access",
            "kits/api-kit",
        ] {
            fs::create_dir_all(root.join("engine").join(dir)).unwrap();
        }
        fs::write(root.join("engine/sources/file.txt"), "x").unwrap();
        assert_eq!(
            module_names(&root),
            names(&["http", "satellite", "torrent"])
        );
    }

    #[test]
    fn test_missing_folders_give_no_names() {
        assert!(module_names(&scratch("empty")).is_empty());
    }

    #[test]
    fn test_exceptions_start_with_the_five_words_and_have_reasons() {
        let words: Vec<&str> = EXCEPTIONS.iter().map(|(word, _)| *word).collect();
        assert_eq!(words, ["direct", "run", "library", "media", "access"]);
        assert!(EXCEPTIONS.iter().all(|(_, reason)| !reason.is_empty()));
    }

    fn core_with(tag: &str, file: &str, text: &str) -> PathBuf {
        let root = scratch(tag);
        fs::create_dir_all(root.join("engine/sources/torrent")).unwrap();
        fs::create_dir_all(root.join("engine/core/src/deep")).unwrap();
        fs::write(root.join("engine/core").join(file), text).unwrap();
        root
    }

    #[test]
    fn test_core_with_the_word_in_code_is_reported_ac1() {
        let root = core_with("code", "src/control.rs", "\n\nfn start_torrent() {}\n");
        assert_eq!(
            check_core(&root),
            vec!["src/control.rs:3 torrent".to_string()]
        );
    }

    #[test]
    fn test_core_with_the_word_only_in_a_comment_passes_ac2() {
        let root = core_with("comment", "src/deep/a.rs", "// torrent\nfn a() {}\n");
        fs::write(root.join("engine/core/src/notes.txt"), "torrent").unwrap();
        assert!(check_core(&root).is_empty());
    }

    #[test]
    fn test_unreadable_core_file_is_treated_as_empty() {
        let root = core_with("bad", "src/deep/bad.rs", "");
        fs::write(root.join("engine/core/src/deep/bad.rs"), [0xff, 0xfe]).unwrap();
        assert!(check_core(&root).is_empty());
    }
}
