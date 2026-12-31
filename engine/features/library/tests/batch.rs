//! Pasted lists and numbered links.

use xd_feature_library::domain::batch::{BatchError, expand, lines};

const LIMIT: usize = 10_000;

#[test]
fn ac1_numbered_pattern_expands_with_leading_zeros() {
    let links = expand("https://a.com/img[001-100].jpg", LIMIT).expect("100 links");
    let expected: Vec<String> = (1..=100)
        .map(|number| format!("https://a.com/img{number:03}.jpg"))
        .collect();
    assert_eq!(links, expected);
}

#[test]
fn ac2_a_million_links_is_refused_and_no_list_is_built() {
    let error = expand("[0000000-9999999]", LIMIT).expect_err("over the limit");
    assert_eq!(error, BatchError::TooMany { limit: LIMIT });
}

#[test]
fn a_plain_link_and_a_folder_word_stay_one_string() {
    assert_eq!(
        expand("https://a.com/a.jpg", LIMIT).unwrap(),
        vec!["https://a.com/a.jpg"]
    );
    assert_eq!(expand("", 1).unwrap(), vec![""]);
    assert_eq!(
        expand("img{001-100}.jpg", LIMIT).unwrap(),
        vec!["img{001-100}.jpg"]
    );
    assert_eq!(expand("a]b", LIMIT).unwrap(), vec!["a]b"]);
}

#[test]
fn letters_expand_and_a_single_letter_stays() {
    assert_eq!(
        expand("file[a-c].bin", LIMIT).unwrap(),
        vec!["filea.bin", "fileb.bin", "filec.bin"]
    );
    assert_eq!(expand("[A-C]", LIMIT).unwrap(), vec!["A", "B", "C"]);
    assert_eq!(expand("[b-b]", LIMIT).unwrap(), vec!["b"]);
}

#[test]
fn the_rightmost_range_changes_fastest() {
    assert_eq!(
        expand("n[1-2][a-b]", LIMIT).unwrap(),
        vec!["n1a", "n1b", "n2a", "n2b"]
    );
}

#[test]
fn width_follows_the_longer_endpoint() {
    assert_eq!(expand("[1-3]", LIMIT).unwrap(), vec!["1", "2", "3"]);
    assert_eq!(expand("[01-3]", LIMIT).unwrap(), vec!["01", "02", "03"]);
    assert_eq!(expand("[8-10]", LIMIT).unwrap(), vec!["08", "09", "10"]);
    assert_eq!(
        expand("[000-002]", LIMIT).unwrap(),
        vec!["000", "001", "002"]
    );
    assert_eq!(expand("[0-2]", LIMIT).unwrap(), vec!["0", "1", "2"]);
}

#[test]
fn an_ipv6_address_is_left_as_written() {
    assert_eq!(
        expand("http://[::1]/a", LIMIT).unwrap(),
        vec!["http://[::1]/a"]
    );
    assert_eq!(
        expand("http://[::1]/[::2]/", LIMIT).unwrap(),
        vec!["http://[::1]/[::2]/"]
    );
    assert_eq!(
        expand("http://[::1]/img[001-002].jpg", LIMIT).unwrap(),
        vec!["http://[::1]/img001.jpg", "http://[::1]/img002.jpg",]
    );
    assert_eq!(
        expand("img[001..100].jpg", LIMIT).unwrap(),
        ["img[001..100].jpg"]
    );
    assert_eq!(expand("[[]]", LIMIT).unwrap(), vec!["[[]]"]);
}

#[test]
fn exactly_the_limit_is_kept_and_one_more_is_refused() {
    let kept = expand("[0000-9999]", LIMIT).expect("10_000 links");
    assert_eq!(kept.len(), LIMIT);
    assert_eq!(kept.first().map(String::as_str), Some("0000"));
    assert_eq!(kept.last().map(String::as_str), Some("9999"));
    assert_eq!(
        expand("[0-10000]", LIMIT).unwrap_err(),
        BatchError::TooMany { limit: LIMIT }
    );
    assert_eq!(
        expand("[1-5]", 2).unwrap_err(),
        BatchError::TooMany { limit: 2 }
    );
    assert_eq!(expand("[1-5]", 5).unwrap(), vec!["1", "2", "3", "4", "5"]);
}

#[test]
fn the_product_of_ranges_stops_at_the_limit() {
    assert_eq!(expand("[1-10][1-5]", 50).unwrap().len(), 50);
    assert_eq!(
        expand("[1-10][1-10]", 50).unwrap_err(),
        BatchError::TooMany { limit: 50 }
    );
    assert_eq!(
        expand("[1-2][1-100]", 50).unwrap_err(),
        BatchError::TooMany { limit: 50 }
    );
}

#[test]
fn a_limit_of_zero_refuses_the_single_link() {
    assert_eq!(
        expand("https://a.com/a.jpg", 0).unwrap_err(),
        BatchError::TooMany { limit: 0 }
    );
    assert_eq!(
        expand("[1-2]", 0).unwrap_err(),
        BatchError::TooMany { limit: 0 }
    );
}

#[test]
fn a_bad_range_points_at_its_opening_bracket() {
    let cases = [
        ("img[100-001].jpg", 3),
        ("img[z-a].jpg", 3),
        ("[a-9]", 0),
        ("[A-z]", 0),
        ("[1-]", 0),
        ("[-1]", 0),
        ("[1-2-3]", 0),
        ("[ab-c]", 0),
        ("[1- 2]", 0),
        ("https://a.com/img[001-100.jpg", 17),
        ("[", 0),
        ("a]b[c", 3),
        ("a[z-a]b[1-]", 1),
        ("café[z-a]", 5),
    ];
    for (pattern, position) in cases {
        assert_eq!(
            expand(pattern, LIMIT).unwrap_err(),
            BatchError::Pattern { position },
            "{pattern}"
        );
    }
}

#[test]
fn a_number_wider_than_u64_is_a_bad_pattern() {
    assert_eq!(
        expand("[1-18446744073709551616]", LIMIT).unwrap_err(),
        BatchError::Pattern { position: 0 }
    );
}

#[test]
fn lines_keep_one_token_per_line_and_number_the_bad_ones() {
    let text = "\nhttps://a.com/a \nbad line\n# comment\nhttps://a.com/b#frag\n";
    assert_eq!(
        lines(text),
        vec![
            Ok("https://a.com/a".to_owned()),
            Err(3),
            Ok("https://a.com/b#frag".to_owned()),
        ]
    );
    assert_eq!(lines(""), Vec::<Result<String, usize>>::new());
    assert_eq!(lines("\n\n#\n"), Vec::<Result<String, usize>>::new());
}

#[test]
fn lines_accept_windows_endings_a_bom_and_trimmed_space() {
    assert_eq!(
        lines("https://a.com/a\r\nhttps://a.com/b\r\n"),
        vec![
            Ok("https://a.com/a".to_owned()),
            Ok("https://a.com/b".to_owned()),
        ]
    );
    assert_eq!(
        lines("\u{feff}https://a.com/a\n"),
        vec![Ok("https://a.com/a".to_owned())]
    );
    assert_eq!(
        lines("  https://a.com/a  "),
        vec![Ok("https://a.com/a".to_owned())]
    );
}

#[test]
fn lines_reject_a_gap_a_tab_and_a_control() {
    assert_eq!(lines("a b"), vec![Err(1)]);
    assert_eq!(lines("a\tb"), vec![Err(1)]);
    assert_eq!(lines("a\u{00a0}b"), vec![Err(1)]);
    assert_eq!(lines("a\u{1}b"), vec![Err(1)]);
}

#[test]
fn a_pasted_pattern_expands_after_it_is_split() {
    let parsed = lines("https://a.com/img[001-002].jpg\n\nhttps://a.com/b.jpg");
    assert_eq!(
        parsed,
        vec![
            Ok("https://a.com/img[001-002].jpg".to_owned()),
            Ok("https://a.com/b.jpg".to_owned()),
        ]
    );
    let pattern = parsed[0].as_ref().expect("the pattern");
    assert_eq!(
        expand(pattern, LIMIT).unwrap(),
        vec!["https://a.com/img001.jpg", "https://a.com/img002.jpg",]
    );
}
