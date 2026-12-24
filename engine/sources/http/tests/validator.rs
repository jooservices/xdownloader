//! The version and the date of a file, read from the headers of the server.
use hyper::{
    HeaderMap,
    header::{ETAG, HeaderValue, LAST_MODIFIED},
};
use xd_core::resume::Validator;
use xd_source_http::{modified_at, validator};

const DATE: &str = "Sun, 06 Nov 1994 08:49:37 GMT";

fn with(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.append(
            hyper::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    headers
}

fn checked(value: &str, strong: bool) -> Option<Validator> {
    Some(Validator {
        value: value.to_owned(),
        strong,
    })
}

#[test]
fn a_strong_etag_is_a_strong_validator() {
    assert_eq!(
        validator(&with(&[("ETag", "\"v1\"")])),
        checked("\"v1\"", true)
    );
}

#[test]
fn an_etag_that_starts_with_w_is_weak() {
    assert_eq!(
        validator(&with(&[("ETag", "W/\"v1\"")])),
        checked("W/\"v1\"", false)
    );
}

#[test]
fn the_date_is_the_version_when_there_is_no_etag() {
    assert_eq!(
        validator(&with(&[("Last-Modified", DATE)])),
        checked(DATE, false)
    );
}

#[test]
fn the_etag_wins_over_the_date() {
    let both = with(&[("Last-Modified", DATE), ("ETag", "\"v1\"")]);
    assert_eq!(validator(&both), checked("\"v1\"", true));
}

#[test]
fn nothing_to_compare_gives_none() {
    assert_eq!(validator(&HeaderMap::new()), None);
}

#[test]
fn a_header_that_is_not_text_gives_none() {
    let mut headers = HeaderMap::new();
    headers.insert(ETAG, HeaderValue::from_bytes(b"\"caf\xe9\"").unwrap());
    headers.insert(LAST_MODIFIED, HeaderValue::from_bytes(b"\xe9").unwrap());
    assert_eq!(validator(&headers), None);
    assert_eq!(modified_at(&headers), None);
}

#[test]
fn modified_at_reads_the_three_forms_of_a_date() {
    for date in [
        DATE,
        "Sunday, 06-Nov-94 08:49:37 GMT",
        "Sun Nov  6 08:49:37 1994",
    ] {
        assert_eq!(
            modified_at(&with(&[("Last-Modified", date)])),
            Some(784_111_777_000),
            "{date}"
        );
    }
}

#[test]
fn modified_at_counts_milliseconds_since_1970_ac2() {
    let date = with(&[("Last-Modified", "Mon, 21 Dec 2026 10:00:00 GMT")]);
    assert_eq!(modified_at(&date), Some(1_797_847_200_000));
    let epoch = with(&[("Last-Modified", "Thu, 01 Jan 1970 00:00:00 GMT")]);
    assert_eq!(modified_at(&epoch), Some(0));
}

#[test]
fn modified_at_is_none_without_a_date_or_with_a_date_before_1970() {
    assert_eq!(modified_at(&HeaderMap::new()), None);
    assert_eq!(modified_at(&with(&[("Last-Modified", "yesterday")])), None);
    let old = with(&[("Last-Modified", "Wed, 31 Dec 1969 23:59:59 GMT")]);
    assert_eq!(modified_at(&old), None);
}
