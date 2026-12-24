//! `safe`: the one rule for the name of an entry. Pure.
use xd_step_extract::safe;

#[test]
fn a_plain_relative_name_stays() {
    assert_eq!(safe("a/b/c.txt").as_deref(), Some("a/b/c.txt"));
    assert_eq!(safe("good.txt").as_deref(), Some("good.txt"));
}

#[test]
fn a_name_with_dots_inside_a_name_stays() {
    assert_eq!(safe("a..b/c...d").as_deref(), Some("a..b/c...d"));
}

#[test]
fn a_name_that_climbs_is_refused() {
    for name in [
        "../evil.txt",
        "../../evil.txt",
        "a/../../evil.txt",
        "a/..",
        "..",
        "a/b/../c",
    ] {
        assert_eq!(safe(name), None, "{name}");
    }
}

#[test]
fn a_backslash_is_a_separator_too() {
    assert_eq!(safe("..\\evil.txt"), None);
    assert_eq!(safe("a\\b.txt").as_deref(), Some("a/b.txt"));
}

#[test]
fn an_absolute_name_is_refused() {
    for name in ["/etc/passwd", "\\windows\\system32", "//server/share/x"] {
        assert_eq!(safe(name), None, "{name}");
    }
}

#[test]
fn a_drive_or_a_stream_is_refused() {
    for name in ["C:/x.txt", "c:x.txt", "C:\\x.txt", "a/b:stream", "a:b"] {
        assert_eq!(safe(name), None, "{name}");
    }
}

#[test]
fn a_name_is_cleaned() {
    assert_eq!(safe("./a//b/./c/").as_deref(), Some("a/b/c"));
    assert_eq!(safe("dir/").as_deref(), Some("dir"));
}

#[test]
fn a_name_with_nothing_in_it_is_refused() {
    for name in ["", ".", "./", "/", "//", "./."] {
        assert_eq!(safe(name), None, "{name:?}");
    }
}

#[test]
fn a_name_with_a_control_character_is_refused() {
    assert_eq!(safe("a\0b"), None);
    assert_eq!(safe("a\nb"), None);
}
