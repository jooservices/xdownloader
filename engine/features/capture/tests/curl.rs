//! Pure cURL command parser tests (`XDWL-298`).

use bytes::Bytes;
use xd_core::source::Purpose;
use xd_feature_capture::domain::curl::{CurlError, parse, parse_with_consent};

fn assert_no_secrets_in(text: &str, forbidden: &[&str]) {
    for secret in forbidden {
        assert!(!text.contains(secret), "leaked {secret:?} in {text:?}");
    }
}

#[test]
fn test_chrome_copy_as_curl_bash_with_twelve_headers_and_body_ac1() {
    let bearer_value = ["Bearer ", "demo", "-", "token"].concat();
    let command = format!(
        r#"curl 'https://api.example.com/v1/export?format=pdf&id=99' \
  -H 'accept: application/json, text/plain, */*' \
  -H 'accept-language: en-US,en;q=0.9' \
  -H 'authorization: {bearer_value}' \
  -H 'cache-control: no-cache' \
  -H 'content-type: application/json' \
  -b 'sid=demo-session; theme=dark' \
  -H 'origin: https://app.example.com' \
  -H 'pragma: no-cache' \
  -H 'referer: https://app.example.com/reports/99' \
  -H 'sec-ch-ua: "Chromium";v="130", "Not?A_Brand";v="99"' \
  -H 'user-agent: Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36' \
  -H 'x-request-id: req-7f3a1c' \
  --data-raw '{{"report":"Q4","include_charts":true,"note":"don'\''t skip"}}' \
  --compressed"#
    );

    let req = parse(&command).expect("Chrome bash cURL must parse");
    let expected_headers: Vec<(String, String)> = [
        ("accept", "application/json, text/plain, */*"),
        ("accept-language", "en-US,en;q=0.9"),
        ("authorization", bearer_value.as_str()),
        ("cache-control", "no-cache"),
        ("content-type", "application/json"),
        ("Cookie", "sid=demo-session; theme=dark"),
        ("origin", "https://app.example.com"),
        ("pragma", "no-cache"),
        ("referer", "https://app.example.com/reports/99"),
        ("sec-ch-ua", r#""Chromium";v="130", "Not?A_Brand";v="99""#),
        (
            "user-agent",
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36",
        ),
        ("x-request-id", "req-7f3a1c"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();

    assert_eq!(
        req.link,
        "https://api.example.com/v1/export?format=pdf&id=99"
    );
    assert_eq!(req.method, "POST");
    assert_eq!(
        req.page.as_deref(),
        Some("https://app.example.com/reports/99")
    );
    assert_eq!(req.purpose, Purpose::User);
    assert_eq!(req.headers.len(), 12);
    assert_eq!(req.headers, expected_headers);
    assert_eq!(
        req.body,
        Some(Bytes::from_static(
            br#"{"report":"Q4","include_charts":true,"note":"don't skip"}"#
        ))
    );
    assert_eq!(req.options["curl"]["compressed"], true);

    assert_no_secrets_in(
        &format!("{req:?}"),
        &["demo-token", "demo-session", "include_charts", "format=pdf"],
    );
}

#[test]
fn test_unknown_option_names_proxy_ntlm_ac2() {
    let err = parse("curl https://a.com --proxy-ntlm").unwrap_err();
    assert_eq!(err, CurlError::UnknownOption("--proxy-ntlm".to_owned()));
    assert!(format!("{err:?}").contains("--proxy-ntlm"));
    assert!(format!("{err}").contains("--proxy-ntlm"));
}

#[test]
fn test_cmd_chrome_caret_quoted_and_multiline() {
    let command = concat!(
        "curl ^\"https://files.example.com/dl?a=1^&b=2^\" ^\r\n",
        "  -H ^\"accept: */*^\" ^\r\n",
        "  -H ^\"sec-ch-ua: ^\\^\"Chromium^\\^\"^\" ^\r\n",
        "  --data-raw ^\"^{^\\^\"path^\\^\":^\\^\"C:^\\^\\dir^\\^\\f.bin^\\^\",^\\^\"hat^\\^\":^\\^\"a^^b^\\^\"^}^\" ^\r\n",
        "  -L -o ^\"C:\\Users\\alice\\Downloads\\report.pdf^\"",
    );

    let req = parse(command).expect("Chrome cmd cURL must parse");
    assert_eq!(req.link, "https://files.example.com/dl?a=1&b=2");
    assert_eq!(req.method, "POST");
    assert_eq!(
        req.headers,
        vec![
            ("accept".to_owned(), "*/*".to_owned()),
            ("sec-ch-ua".to_owned(), r#""Chromium""#.to_owned()),
        ]
    );
    assert_eq!(
        req.body,
        Some(Bytes::from_static(
            br#"{"path":"C:\dir\f.bin","hat":"a^b"}"#
        ))
    );
    assert_eq!(req.options["curl"]["follow_redirects"], true);
    assert_eq!(req.options["curl"]["name"], "report.pdf");
}

#[test]
fn test_cmd_classic_double_quoted_and_curl_exe() {
    let command = concat!(
        "curl.exe \"https://example.com/item?x=1&y=2\" ^\n",
        "  -X PUT ^\n",
        "  -H \"X-Caret: keep^hat\" ^\n",
        "  -H \"X-Esc: \\\"q\\\" and \\\\ slash\" ^\n",
        "  -d \"payload\" ^\n",
        "  -o C:\\temp\\out.zip",
    );

    let req = parse(command).expect("classic cmd cURL must parse");
    assert_eq!(req.link, "https://example.com/item?x=1&y=2");
    assert_eq!(req.method, "PUT");
    assert_eq!(
        req.headers,
        vec![
            ("X-Caret".to_owned(), "keep^hat".to_owned()),
            ("X-Esc".to_owned(), "\"q\" and \\ slash".to_owned()),
        ]
    );
    assert_eq!(req.body, Some(Bytes::from_static(b"payload")));
    assert_eq!(req.options["curl"]["name"], "out.zip");
}

#[test]
fn test_cmd_unquoted_caret_escapes_and_line_continuation() {
    let req = parse("curl https://a.com/?x=1^&y=2 ^\n  -A MyAgent^/1.0").unwrap();
    assert_eq!(req.link, "https://a.com/?x=1&y=2");
    assert_eq!(req.method, "GET");
    assert_eq!(
        req.headers,
        vec![("User-Agent".to_owned(), "MyAgent/1.0".to_owned())]
    );
}

#[test]
fn test_bash_quoting_escapes_and_ansi_c() {
    let command = concat!(
        "curl \"https://a.com/p\" \\\r\n",
        "  -H \"X-Dbl: \\\"quoted\\\" \\\\ \\$ \\` \\z\" \\\n",
        "  -H \"line\\\ncont\" \\\n",
        "  -H $'X-Ansi: a\\nb\\rc\\td\\'e\\\"f\\\\g\\x41\\q' \\\n",
        "  -A Hello\\ World \\\n",
        "  --data-raw '@literal-not-a-file'",
    );
    let req = parse(command).expect("bash escapes must parse");
    assert_eq!(req.link, "https://a.com/p");
    assert_eq!(req.method, "POST");
    assert_eq!(
        req.headers,
        vec![
            ("X-Dbl".to_owned(), "\"quoted\" \\ $ ` \\z".to_owned()),
            ("X-Ansi".to_owned(), "a\nb\rc\td'e\"f\\gA\\q".to_owned()),
            ("User-Agent".to_owned(), "Hello World".to_owned()),
        ]
    );
    assert_eq!(req.body, Some(Bytes::from_static(b"@literal-not-a-file")));
}

#[test]
fn test_all_known_short_long_attached_and_combined_options() {
    let user_flag = ["-u ", "alice", ":", "pw"].concat();
    let command = format!(
        "curl -LXPOST -H'X-One: 1' --header='X-Two: 2' -H 'X-Empty;' -H 'X-Ignored' \
         --user-agent=Agent/2 -e 'https://ref.test/p;auto' --referer https://ref.test/2 \
         -b 'a=1' --cookie='b=2' -b '' {user_flag} --user bob \
         -da=1 --data=b=2 --data-binary c=3 --data-raw=d=4 \
         --location --compressed --output=/etc/passwd -- https://example.com/upload"
    );
    let req = parse(&command).expect("all known options must parse");

    assert_eq!(req.link, "https://example.com/upload");
    assert_eq!(req.method, "POST");
    assert_eq!(req.page.as_deref(), Some("https://ref.test/2"));
    assert_eq!(
        req.headers,
        vec![
            ("X-One".to_owned(), "1".to_owned()),
            ("X-Two".to_owned(), "2".to_owned()),
            ("X-Empty".to_owned(), String::new()),
            ("User-Agent".to_owned(), "Agent/2".to_owned()),
            ("Referer".to_owned(), "https://ref.test/p".to_owned()),
            ("Referer".to_owned(), "https://ref.test/2".to_owned()),
            ("Cookie".to_owned(), "a=1; b=2".to_owned()),
            ("Authorization".to_owned(), "Basic YWxpY2U6cHc=".to_owned()),
            ("Authorization".to_owned(), "Basic Ym9iOg==".to_owned()),
        ]
    );
    assert_eq!(req.body, Some(Bytes::from_static(b"a=1&b=2&c=3&d=4")));
    assert_eq!(req.options["curl"]["follow_redirects"], true);
    assert_eq!(req.options["curl"]["compressed"], true);
    assert_eq!(req.options["curl"]["name"], "passwd");
}

#[test]
fn test_refuses_file_arguments() {
    assert_eq!(
        parse("curl -d @secret.json https://a.com").unwrap_err(),
        CurlError::FileRefused("@secret.json".to_owned())
    );
    assert_eq!(
        parse("curl --data-binary @/etc/passwd https://a.com").unwrap_err(),
        CurlError::FileRefused("@/etc/passwd".to_owned())
    );
    assert_eq!(
        parse("curl -d@/tmp/body.bin https://a.com").unwrap_err(),
        CurlError::FileRefused("@/tmp/body.bin".to_owned())
    );
    assert_eq!(
        parse("curl -H @headers.txt https://a.com").unwrap_err(),
        CurlError::FileRefused("@headers.txt".to_owned())
    );
    assert_eq!(
        parse("curl -b cookies.txt https://a.com").unwrap_err(),
        CurlError::FileRefused("cookies.txt".to_owned())
    );
    assert_eq!(
        parse("curl -b @cookies.txt https://a.com").unwrap_err(),
        CurlError::FileRefused("@cookies.txt".to_owned())
    );
}

#[test]
fn test_insecure_requires_consent() {
    assert_eq!(
        parse("curl -k https://self-signed.test/file.bin").unwrap_err(),
        CurlError::NeedsConsent
    );
    assert_eq!(
        parse("curl --insecure https://self-signed.test/file.bin").unwrap_err(),
        CurlError::NeedsConsent
    );
    assert_eq!(
        parse("curl -Lk https://self-signed.test/file.bin").unwrap_err(),
        CurlError::NeedsConsent
    );
}

#[test]
fn test_insecure_accepted_only_with_explicit_consent_ac1() {
    assert_eq!(
        parse_with_consent("curl -k https://self-signed.test/file.bin", false).unwrap_err(),
        CurlError::NeedsConsent
    );

    let short = parse_with_consent("curl -k https://self-signed.test/file.bin", true).unwrap();
    assert_eq!(short.link, "https://self-signed.test/file.bin");
    assert_eq!(short.options["curl"]["insecure_tls"], true);

    let long =
        parse_with_consent("curl --insecure https://self-signed.test/file.bin", true).unwrap();
    assert_eq!(long.options["curl"]["insecure_tls"], true);

    // Without -k / --insecure, consent does not mark the request as insecure.
    let normal = parse_with_consent("curl https://normal.test/file.bin", true).unwrap();
    assert!(!normal.options.contains_key("curl"));
}

#[test]
fn test_unknown_options_never_leak_values() {
    let err = parse("curl https://a.com --proxy-user=alice:topsecret").unwrap_err();
    assert_eq!(err, CurlError::UnknownOption("--proxy-user".to_owned()));
    assert!(!format!("{err:?}").contains("topsecret"));
    assert!(!format!("{err}").contains("topsecret"));

    let err = parse("curl https://a.com -zCookie:sid=secret").unwrap_err();
    assert_eq!(err, CurlError::UnknownOption("-z".to_owned()));
    assert!(!format!("{err:?}").contains("secret"));

    let err = parse("curl https://a.com -Lz").unwrap_err();
    assert_eq!(err, CurlError::UnknownOption("-z".to_owned()));

    let err = parse("curl https://a.com --compressed=yes").unwrap_err();
    assert_eq!(err, CurlError::UnknownOption("--compressed".to_owned()));
}

#[test]
fn test_error_debug_and_display_redact_sensitive_data() {
    let file_err = parse("curl -d @/home/alice/private-cookies.txt https://a.com").unwrap_err();
    assert!(matches!(file_err, CurlError::FileRefused(_)));
    assert_no_secrets_in(&format!("{file_err:?}"), &["private-cookies"]);
    assert_no_secrets_in(&format!("{file_err}"), &["private-cookies"]);

    let weird_opt = parse("curl https://a.com --authorization:Bearer\\ secret_tok").unwrap_err();
    assert!(matches!(weird_opt, CurlError::UnknownOption(_)));
    assert_no_secrets_in(&format!("{weird_opt:?}"), &["secret_tok"]);
    assert_no_secrets_in(&format!("{weird_opt}"), &["secret_tok"]);
}

#[test]
fn test_error_formatting_variants() {
    assert_eq!(format!("{:?}", CurlError::NotCurl), "NotCurl");
    assert_eq!(format!("{}", CurlError::NotCurl), "not a curl command");
    assert_eq!(format!("{:?}", CurlError::NeedsConsent), "NeedsConsent");
    assert_eq!(
        format!("{}", CurlError::NeedsConsent),
        "insecure tls option requires consent"
    );
}

#[test]
fn test_not_curl_and_malformed_inputs() {
    for bad in [
        "",
        "   \r\n\t  ",
        "wget https://a.com",
        "https://a.com",
        "curl",
        "curl -k",
        "curl not-a-url",
        "curl https://a.com https://b.com",
        "curl 'https://a.com",
        "curl \"https://a.com",
        "curl $'https://a.com",
        "curl ^\"https://a.com",
        "curl.exe \"https://a.com",
        "curl https://a.com -X",
        "curl https://a.com -X ''",
        "curl https://a.com --header",
        "curl https://a.com -",
        "curl --request=",
        "curl https://a.com --request=",
    ] {
        assert_eq!(
            parse(bad).unwrap_err(),
            CurlError::NotCurl,
            "expected NotCurl for {bad:?}"
        );
    }
}

#[test]
fn test_output_name_sanitization_and_edge_cases() {
    let req = parse("curl https://a.com/f -o ../../dir/sub/my:file?.zip").unwrap();
    assert_eq!(req.options["curl"]["name"], "my_file_.zip");

    let bare = parse("curl https://a.com/f -o archive.tar.gz").unwrap();
    assert_eq!(bare.options["curl"]["name"], "archive.tar.gz");

    // Trailing slash, dot, dot-dot, or stdout dash produce no output name.
    for raw in ["/", ".", "..", "-", ""] {
        let cmd = format!("curl https://a.com/f -o '{raw}'");
        let req = parse(&cmd).unwrap();
        assert!(req.options.is_empty(), "expected no options for -o {raw:?}");
    }
}

#[test]
fn test_bash_and_cmd_edge_escapes_and_empty_headers() {
    // Non-cmd caret, bare $, trailing backslash, ANSI hex lowercase/uppercase/invalid, empty header/referer.
    let bash = parse(
        "curl https://a.com/x^y/$var -H $'X-Hex: \\x6a\\x4B\\xZZ\\x1' -H ': orphan' -H ';' -e ';auto' \\",
    )
    .unwrap();
    assert_eq!(bash.link, "https://a.com/x^y/$var");
    assert_eq!(bash.page, None);
    assert_eq!(
        bash.headers,
        vec![("X-Hex".to_owned(), "jK\\xZZ\\x1".to_owned())]
    );

    // Cmd double-quoted single backslash before non-quote char, caret-quoted line continuation, trailing caret.
    let cmd = parse(concat!(
        "curl.exe \"https://a.com/f\" -H \"X-Path: C:\\dir\\file\" ",
        "-d ^\"line1^\r\nline2^\" ^",
    ))
    .unwrap();
    assert_eq!(cmd.link, "https://a.com/f");
    assert_eq!(
        cmd.headers,
        vec![("X-Path".to_owned(), "C:\\dir\\file".to_owned())]
    );
    assert_eq!(cmd.body, Some(Bytes::from_static(b"line1line2")));
}

#[test]
fn test_unclosed_escape_at_eof_returns_not_curl() {
    for bad in [
        "curl \"https://a.com\\",
        "curl $'https://a.com\\",
        "curl ^\"https://a.com^",
    ] {
        assert_eq!(parse(bad).unwrap_err(), CurlError::NotCurl);
    }
}
