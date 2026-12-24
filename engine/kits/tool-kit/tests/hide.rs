use xd_tool_kit::hide;

#[test]
fn test_link_keeps_only_scheme_host_and_ending_ac1() {
    assert_eq!(
        hide::link("https://joe:PW@a.com/x/report.pdf?token=TOKEN#f"),
        "https://a.com/….pdf"
    );
}

#[test]
fn test_link_from_the_ticket_example() {
    assert_eq!(
        hide::link("https://user:pw@a.com/x/y.zip?token=1"),
        "https://a.com/….zip"
    );
}

#[test]
fn test_link_without_path_stays_a_bare_host() {
    assert_eq!(hide::link("https://a.com"), "https://a.com");
    assert_eq!(hide::link("https://a.com/"), "https://a.com");
}

#[test]
fn test_link_with_only_query_or_fragment_hides_them() {
    assert_eq!(hide::link("https://a.com?token=T"), "https://a.com/…");
    assert_eq!(hide::link("https://a.com/#frag"), "https://a.com/…");
    assert_eq!(hide::link("https://a.com#frag"), "https://a.com/…");
}

#[test]
fn test_link_drops_port_and_user_info_without_password() {
    assert_eq!(hide::link("http://a.com:8080/f.zip"), "http://a.com/….zip");
    assert_eq!(hide::link("ftp://joe@h.org/x"), "ftp://h.org/…");
}

#[test]
fn test_link_keeps_an_ipv6_host() {
    assert_eq!(hide::link("http://[::1]:80/a.bin"), "http://[::1]/….bin");
}

#[test]
fn test_link_user_info_with_an_at_sign_in_the_path_is_not_user_info() {
    assert_eq!(hide::link("https://a.com/x@y.txt"), "https://a.com/….txt");
}

#[test]
fn test_link_ending_comes_only_from_the_last_segment_of_the_path() {
    assert_eq!(hide::link("https://a.com/v1.2/file"), "https://a.com/…");
    assert_eq!(
        hide::link("https://a.com/a.tar.gz?x=.evil"),
        "https://a.com/….gz"
    );
    assert_eq!(hide::link("https://a.com/file?x=.zip"), "https://a.com/…");
}

#[test]
fn test_link_ending_must_be_short_and_plain() {
    assert_eq!(hide::link("https://a.com/x.a-b"), "https://a.com/…");
    assert_eq!(hide::link("https://a.com/x.abcdefghi"), "https://a.com/…");
    assert_eq!(hide::link("https://a.com/x."), "https://a.com/…");
    assert_eq!(hide::link("https://a.com/.hidden"), "https://a.com/…");
}

#[test]
fn test_link_keeps_the_scheme_as_written() {
    assert_eq!(hide::link("HTTPS://A.com/x.PDF"), "HTTPS://A.com/….PDF");
}

#[test]
fn test_link_that_is_not_a_link_is_hidden_completely() {
    assert_eq!(hide::link("not a link"), "…");
    assert_eq!(hide::link("1http://a.com/x"), "…");
    assert_eq!(hide::link("://a.com/x"), "…");
    assert_eq!(hide::link("https:///x"), "…");
    assert_eq!(hide::link("https://joe:pw@/x"), "…");
    assert_eq!(hide::link(""), "…");
}

#[test]
fn test_text_without_private_data_is_unchanged_ac3() {
    let same = "disk full, 5 bytes missing";
    assert_eq!(hide::text(same), same);
    assert_eq!(hide::text(""), "");
    assert_eq!(hide::text("cookies are tasty"), "cookies are tasty");
}

#[test]
fn test_text_hides_every_link() {
    assert_eq!(
        hide::text("from https://a.com/x/f.zip?t=MARK1 to http://u:p@b.org/d/g.iso#z done"),
        "from https://a.com/….zip to http://b.org/….iso done"
    );
}

#[test]
fn test_text_keeps_the_punctuation_after_a_link() {
    assert_eq!(
        hide::text("see https://a.com/x?t=1."),
        "see https://a.com/…."
    );
    assert_eq!(hide::text("(https://a.com/f.zip)"), "(https://a.com/….zip)");
    assert_eq!(
        hide::text("https://a.com/f.zip, then"),
        "https://a.com/….zip, then"
    );
}

#[test]
fn test_text_stops_a_link_at_quotes() {
    assert_eq!(
        hide::text(r#"url: "https://a.com/x?token=MARK2" ok"#),
        r#"url: "https://a.com/…" ok"#
    );
}

#[test]
fn test_text_hides_bearer_tokens() {
    assert_eq!(
        hide::text("sent Bearer abc.DEF-1_2~3+4/5== now"),
        "sent Bearer … now"
    );
    assert_eq!(hide::text("bearer   tok"), "bearer   …");
}

#[test]
fn test_text_hides_the_value_of_a_cookie_header() {
    assert_eq!(hide::text("Cookie: sid=MARK1; other=2"), "Cookie: …");
    assert_eq!(hide::text("set-cookie: a=b; Path=/"), "set-cookie: …");
    assert_eq!(hide::text("Cookie:"), "Cookie:…");
}

#[test]
fn test_text_cookie_value_ends_at_the_line_end() {
    assert_eq!(
        hide::text("Cookie: a=1\r\nHost: x\nCookie: b=2\nend"),
        "Cookie: …\r\nHost: x\nCookie: …\nend"
    );
}

#[test]
fn test_text_hides_other_secret_headers() {
    assert_eq!(
        hide::text("Authorization: Basic dXNlcjpwdw=="),
        "Authorization: …"
    );
    assert_eq!(
        hide::text("Proxy-Authorization: Bearer abc"),
        "Proxy-Authorization: …"
    );
    assert_eq!(hide::text("X-Api-Key: K123"), "X-Api-Key: …");
}

#[test]
fn test_text_hides_quoted_values_and_keeps_the_quotes() {
    assert_eq!(
        hide::text(r#"{"cookie": "MARK1", "accept": "x"}"#),
        r#"{"cookie": "…", "accept": "x"}"#
    );
    assert_eq!(
        hide::text(r#"Request { cookie: "MARK1", id: 7 }"#),
        r#"Request { cookie: "…", id: 7 }"#
    );
}

#[test]
fn test_text_hides_a_cookie_given_as_key_and_value() {
    assert_eq!(hide::text("cookie=MARK1"), "cookie=…");
}

#[test]
fn test_text_is_stable_when_hidden_twice() {
    let once = hide::text("Cookie: a=1 and Bearer zz at https://a.com/x/y.pdf?t=1");
    assert_eq!(hide::text(&once), once);
}

#[test]
fn test_link_scheme_may_hold_plus_minus_and_dot() {
    assert_eq!(
        hide::link("git+ssh://h.org/a/b.git"),
        "git+ssh://h.org/….git"
    );
    assert_eq!(hide::link("x-y.z://h.org"), "x-y.z://h.org");
    assert_eq!(hide::link("a_b://h.org/x"), "…");
}
