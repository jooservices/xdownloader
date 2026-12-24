use hyper::header::{HeaderMap, HeaderValue};
use xd_source_http::{ContentRange, content_range, file_name};

fn named(disposition: &[u8], url: &str) -> String {
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-disposition",
        HeaderValue::from_bytes(disposition).unwrap(),
    );
    file_name(&headers, url)
}

#[test]
fn the_name_comes_from_the_header_first() {
    assert_eq!(
        named(b"attachment; filename=\"a b.pdf\"", "http://h/x.bin"),
        "a b.pdf"
    );
    assert_eq!(
        named(b"attachment; filename=plain.pdf", "http://h/x.bin"),
        "plain.pdf"
    );
    assert_eq!(
        named(b"inline;filename=a.pdf;size=3", "http://h/x.bin"),
        "a.pdf"
    );
    assert_eq!(
        named(b"ATTACHMENT; FileName=\"up.pdf\"", "http://h/x.bin"),
        "up.pdf"
    );
}

#[test]
fn the_encoded_name_wins_over_the_plain_one() {
    let value = b"attachment; filename=\"fallback.pdf\"; filename*=UTF-8''b%C3%A0i%201.pdf";
    assert_eq!(named(value, "http://h/x.bin"), "bài 1.pdf");
    let reversed = b"attachment; filename*=UTF-8'vi'b%C3%A0i.pdf; filename=\"fallback.pdf\"";
    assert_eq!(named(reversed, "http://h/x.bin"), "bài.pdf");
}

#[test]
fn the_encoded_name_may_be_latin_1() {
    let value = b"attachment; filename*=ISO-8859-1''b%E0i.pdf";
    assert_eq!(named(value, "http://h/x.bin"), "bài.pdf");
}

#[test]
fn an_encoded_name_that_cannot_be_read_falls_back() {
    for value in [
        &b"attachment; filename*=UTF-8''%FF%FE; filename=\"ok.pdf\""[..],
        b"attachment; filename*=KOI8-R''abc; filename=\"ok.pdf\"",
        b"attachment; filename*=nonsense; filename=\"ok.pdf\"",
        b"attachment; filename*=UTF-8''; filename=\"ok.pdf\"",
        b"attachment; filename*=UTF-8'vi; filename=\"ok.pdf\"",
    ] {
        assert_eq!(named(value, "http://h/x.bin"), "ok.pdf");
    }
}

#[test]
fn quoted_names_may_hold_escapes_and_semicolons() {
    assert_eq!(
        named(b"attachment; filename=\"a\\\"b;c.pdf\"", "http://h/x"),
        "a\"b;c.pdf"
    );
}

#[test]
fn a_backslash_outside_quotes_is_part_of_the_name() {
    assert_eq!(
        named(b"attachment; filename=a\\b.pdf", "http://h/x"),
        "a\\b.pdf"
    );
}

#[test]
fn raw_bytes_in_the_header_are_utf_8_or_latin_1() {
    assert_eq!(
        named("attachment; filename=\"bài.pdf\"".as_bytes(), "http://h/x"),
        "bài.pdf"
    );
    assert_eq!(
        named(b"attachment; filename=\"b\xe0i.pdf\"", "http://h/x"),
        "bài.pdf"
    );
}

#[test]
fn an_empty_or_missing_name_falls_back_to_the_address() {
    for value in [
        &b"attachment"[..],
        b"attachment; filename=\"\"",
        b"attachment; filename=",
        b"attachment; size=3",
        b"",
    ] {
        assert_eq!(
            named(value, "http://h/dir/my%20file.bin?x=1#top"),
            "my file.bin"
        );
    }
}

#[test]
fn the_name_comes_from_the_last_part_of_the_final_address() {
    let none = HeaderMap::new();
    assert_eq!(file_name(&none, "https://h/a/b/c.tar.gz"), "c.tar.gz");
    assert_eq!(file_name(&none, "https://h/a/b%20c.txt?token=1"), "b c.txt");
    assert_eq!(file_name(&none, "https://h/%E1%BA%A3nh.png"), "ảnh.png");
}

#[test]
fn the_name_is_download_when_nothing_is_known() {
    let none = HeaderMap::new();
    for url in [
        "https://h",
        "https://h/",
        "https://h/dir/",
        "https://h/?x=1",
        "not an address",
        "mailto:me@example.org",
    ] {
        assert_eq!(file_name(&none, url), "download", "{url}");
    }
}

#[test]
fn a_range_of_bytes_is_read_with_an_exclusive_end() {
    assert_eq!(
        content_range("bytes 0-0/1000"),
        Some(ContentRange {
            start: 0,
            end: 1,
            size: Some(1000)
        })
    );
    assert_eq!(
        content_range("bytes 10-19/*"),
        Some(ContentRange {
            start: 10,
            end: 20,
            size: None
        })
    );
    assert_eq!(
        content_range("  bytes 5-9/10 "),
        Some(ContentRange {
            start: 5,
            end: 10,
            size: Some(10)
        })
    );
}

#[test]
fn a_range_that_makes_no_sense_is_not_read() {
    for value in [
        "",
        "bytes",
        "bytes */100",
        "bytes 5-4/10",
        "bytes 0-10/10",
        "bytes a-b/10",
        "bytes 0-b/10",
        "bytes 0-1/x",
        "bytes 0/10",
        "bytes 0-1",
        "items 0-1/10",
        "bytes 0-18446744073709551615/*",
    ] {
        assert_eq!(content_range(value), None, "{value:?}");
    }
}
