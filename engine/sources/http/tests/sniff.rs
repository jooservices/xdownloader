use xd_source_http::is_page_instead;

const DOCTYPE: &[u8] = b"<!doctype html><title>Sign in</title>";

#[test]
fn a_sign_in_page_in_place_of_a_zip_is_found() {
    assert!(is_page_instead(
        "a.zip",
        false,
        Some("text/html"),
        b"<!doctype html>"
    ));
}

#[test]
fn the_type_alone_is_enough_also_with_parameters_and_capitals() {
    assert!(is_page_instead("a.zip", false, Some("text/html"), b"PK"));
    assert!(is_page_instead(
        "a.zip",
        false,
        Some("Text/HTML; charset=utf-8"),
        b"PK"
    ));
}

#[test]
fn the_first_bytes_alone_are_enough() {
    assert!(is_page_instead("a.zip", false, None, DOCTYPE));
    assert!(is_page_instead("a.zip", false, None, b"<HTML lang=en>"));
    assert!(is_page_instead(
        "a.zip",
        false,
        Some("application/zip"),
        b"  \r\n\t<!DocType html>"
    ));
    assert!(is_page_instead("a.zip", false, None, b"\xEF\xBB\xBF<html>"));
}

#[test]
fn a_real_file_is_not_a_page() {
    assert!(!is_page_instead(
        "a.zip",
        false,
        Some("application/zip"),
        b"PK\x03\x04"
    ));
    assert!(!is_page_instead("a.zip", false, None, b""));
    assert!(!is_page_instead("a.zip", false, Some("text/plain"), b"<ht"));
    assert!(!is_page_instead("a.zip", false, None, b"   "));
}

#[test]
fn a_page_that_was_asked_for_is_not_a_failure() {
    for name in ["index.html", "INDEX.HTM", "login.php", "a.b.html"] {
        assert!(!is_page_instead(name, false, Some("text/html"), DOCTYPE));
    }
}

#[test]
fn no_ending_means_a_page_only_when_the_user_added_the_link_by_hand() {
    for name in ["download", "file.", ".hidden"] {
        assert!(!is_page_instead(name, true, Some("text/html"), DOCTYPE));
        assert!(is_page_instead(name, false, Some("text/html"), DOCTYPE));
    }
}

#[test]
fn another_ending_is_not_a_page_even_by_hand() {
    assert!(is_page_instead("a.zip", true, Some("text/html"), DOCTYPE));
}
