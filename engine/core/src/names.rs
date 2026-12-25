//! Names of saved files: decoded from the bytes of a server and made legal for a system.
use encoding_rs::{Encoding, UTF_8, WINDOWS_1258};
use unicode_normalization::UnicodeNormalization;

/// The system that keeps the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    /// Windows.
    Windows,
    /// macOS.
    Mac,
    /// Linux.
    Linux,
}

/// Bytes a file system takes for one name; Windows counts UTF-16 units.
const LONGEST: usize = 255;

/// The unfinished file is the longest form of a name, so it must fit too.
const UNFINISHED: &str = ".dang-tai";

/// The text of a name: UTF-8, else the charset of the header, else Windows-1258.
pub fn decode(raw: &[u8], charset: Option<&str>) -> String {
    if let Ok(text) = std::str::from_utf8(raw) {
        return text.to_owned();
    }
    let encoding = charset
        .and_then(|label| Encoding::for_label_no_replacement(label.as_bytes()))
        .filter(|encoding| *encoding != UTF_8)
        .unwrap_or(WINDOWS_1258);
    encoding.decode_without_bom_handling(raw).0.into_owned()
}

/// The name in NFC, allowed on `system`, without a way out of the folder.
pub fn legal(name: &str, system: System) -> String {
    let replaced: String = name.nfc().map(|ch| allowed(ch, system)).collect();
    let cleaned = trim_end(without_leading_dots(&replaced));
    unreserved(
        shortened(&unreserved(or_download(cleaned), system), system),
        system,
    )
}

fn allowed(ch: char, system: System) -> char {
    let windows_only = system == System::Windows && "<>:\"|?*".contains(ch);
    if ch == '/' || ch == '\\' || ch.is_control() || windows_only {
        '_'
    } else {
        ch
    }
}

/// One dot makes a hidden file and stays; two or more could leave the folder.
fn without_leading_dots(name: &str) -> &str {
    if name.starts_with("..") {
        name.trim_start_matches('.')
    } else {
        name
    }
}

fn trim_end(name: &str) -> &str {
    name.trim_end_matches(['.', ' '])
}

fn or_download(name: &str) -> &str {
    if name.is_empty() { "download" } else { name }
}

fn unreserved(name: impl Into<String>, system: System) -> String {
    let name = name.into();
    if system == System::Windows && is_reserved(&name) {
        format!("_{name}")
    } else {
        name
    }
}

fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || is_port(&stem)
}

// Windows also reserves the superscript digits:
// https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file
fn is_port(stem: &str) -> bool {
    let number = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    matches!(
        number,
        Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
    )
}

/// Cuts the name before its ending. An ending over half the room is cut like the rest.
fn shortened(name: &str, system: System) -> String {
    let width: fn(char) -> usize = match system {
        System::Windows => char::len_utf16,
        System::Mac | System::Linux => char::len_utf8,
    };
    let length = |text: &str| text.chars().map(width).sum::<usize>();
    let room = LONGEST - length(UNFINISHED);
    if length(name) <= room {
        return name.to_owned();
    }
    let dot = name
        .rfind('.')
        .filter(|&at| at > 0 && length(&name[at..]) <= room / 2);
    let (stem, ending) = name.split_at(dot.unwrap_or(name.len()));
    let mut left = room - length(ending);
    let cut: String = stem
        .chars()
        .take_while(|&ch| {
            let fits = width(ch) <= left;
            left = left.saturating_sub(width(ch));
            fits
        })
        .collect();
    format!("{}{ending}", or_download(trim_end(&cut)))
}

#[cfg(test)]
mod tests {
    use super::{System, decode, legal};

    const SYSTEMS: [System; 3] = [System::Windows, System::Mac, System::Linux];

    #[test]
    fn a_vietnamese_name_is_the_same_on_every_system_ac1() {
        // The bytes of filename*=UTF-8''B%C3%A0i%20gi%E1%BA%A3ng.pdf, then the decomposed form.
        let composed: &[u8] = b"B\xC3\xA0i gi\xE1\xBA\xA3ng.pdf";
        let decomposed: &[u8] = b"Ba\xCC\x80i gia\xCC\x89ng.pdf";
        // Windows-1258: a with grave is one byte, the hook above follows its letter.
        let vietnamese: &[u8] = b"B\xE0i gia\xD2ng.pdf";
        for system in SYSTEMS {
            for raw in [composed, decomposed, vietnamese] {
                assert_eq!(
                    legal(&decode(raw, None), system),
                    "B\u{e0}i gi\u{1ea3}ng.pdf"
                );
            }
        }
    }

    #[test]
    fn utf_8_wins_over_the_charset_of_the_header() {
        assert_eq!(decode("bài".as_bytes(), Some("windows-1252")), "bài");
    }

    #[test]
    fn the_charset_of_the_header_is_used_when_it_is_not_utf_8() {
        assert_eq!(decode(b"b\xE0i \xF0", Some("ISO-8859-1")), "bài ð");
        assert_eq!(decode(b"\xC0", Some("koi8-r")), "ю");
    }

    #[test]
    fn windows_1258_is_the_last_choice() {
        for charset in [None, Some("nonsense"), Some("utf-8"), Some("iso-2022-kr")] {
            assert_eq!(decode(b"\xF0", charset), "đ", "{charset:?}");
        }
    }

    #[test]
    fn windows_names_are_replaced_in_a_stable_way_ac2() {
        for (name, expected) in [
            ("CON.txt", "_CON.txt"),
            ("a:b?.zip", "a_b_.zip"),
            ("x. ", "x"),
            ("../../evil.sh", "_.._evil.sh"),
        ] {
            assert_eq!(legal(name, System::Windows), expected);
            assert_eq!(legal(name, System::Windows), expected);
            assert_eq!(legal(expected, System::Windows), expected);
        }
    }

    #[test]
    fn separators_and_control_characters_are_replaced_everywhere() {
        for system in SYSTEMS {
            assert_eq!(legal("a/b\\c\0d\ne\u{7f}f\u{9f}", system), "a_b_c_d_e_f_");
        }
    }

    #[test]
    fn only_windows_forbids_its_own_characters_and_names() {
        for system in [System::Mac, System::Linux] {
            assert_eq!(legal("<>:\"|?*", system), "<>:\"|?*");
            assert_eq!(legal("CON.txt", system), "CON.txt");
        }
        assert_eq!(legal("<>:\"|?*", System::Windows), "_______");
    }

    #[test]
    fn every_reserved_name_gets_a_mark() {
        let mut names: Vec<String> = ["CON", "PRN", "AUX", "NUL"].map(String::from).to_vec();
        names.extend((1..=9).flat_map(|n| [format!("COM{n}"), format!("LPT{n}")]));
        for name in names {
            for form in [
                name.clone(),
                name.to_lowercase(),
                format!("{name}.tar.gz"),
                format!("{name} .txt"),
            ] {
                assert_eq!(legal(&form, System::Windows), format!("_{form}"));
            }
        }
    }

    #[test]
    fn a_port_with_a_superscript_digit_is_reserved() {
        for name in ["COM¹", "COM²", "COM³", "LPT¹", "LPT²", "LPT³"] {
            for form in [name.to_owned(), format!("{name}.txt"), name.to_lowercase()] {
                assert_eq!(legal(&form, System::Windows), format!("_{form}"));
            }
        }
    }

    #[test]
    fn names_that_only_look_reserved_stay() {
        for name in ["CONSOLE", "COM0", "COM10", "LPT", "a.CON", "_CON"] {
            assert_eq!(legal(name, System::Windows), name);
        }
    }

    #[test]
    fn dots_at_the_start_and_dots_and_spaces_at_the_end_are_removed() {
        for system in SYSTEMS {
            assert_eq!(legal(".hidden", system), ".hidden");
            assert_eq!(legal("...a. . ", system), "a");
        }
    }

    #[test]
    fn an_empty_result_is_download() {
        for name in ["", ".", "..", "   ", ".. ..", " . "] {
            for system in SYSTEMS {
                assert_eq!(legal(name, system), "download", "{name:?}");
            }
        }
    }

    // 255 less the 9 of ".dang-tai".
    const ROOM: usize = 246;

    #[test]
    fn a_long_name_is_cut_and_keeps_its_ending() {
        let name = format!("{}.pdf", "a".repeat(300));
        for system in SYSTEMS {
            assert_eq!(
                legal(&name, system),
                format!("{}.pdf", "a".repeat(ROOM - 4))
            );
        }
        let exact = "a".repeat(ROOM);
        assert_eq!(legal(&exact, System::Linux), exact);
        assert_eq!(legal(&format!("{exact}a"), System::Linux), exact);
    }

    #[test]
    fn the_length_is_counted_as_the_system_counts_it() {
        // "ả" is 3 bytes and 1 UTF-16 unit, "😀" is 4 bytes and 2 units.
        let marks = "ả".repeat(300);
        assert_eq!(legal(&marks, System::Linux), "ả".repeat(ROOM / 3));
        assert_eq!(legal(&marks, System::Mac), "ả".repeat(ROOM / 3));
        assert_eq!(legal(&marks, System::Windows), "ả".repeat(ROOM));
        let faces = "😀".repeat(300);
        assert_eq!(legal(&faces, System::Linux), "😀".repeat(ROOM / 4));
        assert_eq!(legal(&faces, System::Windows), "😀".repeat(ROOM / 2));
    }

    #[test]
    fn an_ending_too_long_to_keep_is_cut_like_the_rest() {
        let name = format!("a.{}", "b".repeat(300));
        assert_eq!(
            legal(&name, System::Linux),
            format!("a.{}", "b".repeat(ROOM - 2))
        );
    }

    #[test]
    fn the_dot_of_a_hidden_file_is_not_an_ending() {
        let name = format!(".{}", "a".repeat(300));
        assert_eq!(
            legal(&name, System::Linux),
            format!(".{}", "a".repeat(ROOM - 1))
        );
    }

    #[test]
    fn a_cut_name_is_still_legal() {
        let spaces = " ".repeat(300);
        assert_eq!(legal(&format!("CON{spaces}x"), System::Windows), "_CON");
        assert_eq!(
            legal(&format!("CON{spaces}x.txt"), System::Windows),
            "_CON.txt"
        );
        assert_eq!(
            legal(&format!("{spaces}x.txt"), System::Linux),
            "download.txt"
        );
        assert_eq!(legal(&format!("{spaces}x"), System::Linux), "download");
    }
}
