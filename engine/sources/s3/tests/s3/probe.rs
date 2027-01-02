use crate::common::{CREDENTIAL, DeadLane, Mini, RefusedLane, TcpLane, reply, source};
use xd_core::{
    control::SecretError,
    source::{Fit, Request, Source, SourceError, Transfer},
};

const LINK: &str = "s3://examplebucket/folder/photo.jpg";

fn failure_code(error: SourceError) -> String {
    match error {
        SourceError::Permanent(failure) => failure.code,
        other => format!("{other:?}"),
    }
}

#[test]
fn only_a_link_of_s3_fits_exactly() {
    let s3 = source(Ok(CREDENTIAL));
    let fit = |link: &str| {
        s3.fit(&Request {
            link: link.to_owned(),
            ..Request::default()
        })
    };
    assert_eq!(fit(LINK), Fit::Exact);
    assert_eq!(fit("https://example.com/file"), Fit::No);
    assert_eq!(fit("not a link"), Fit::No);
    assert_eq!(s3.id(), "s3");
    assert!(matches!(s3.transfer(), Transfer::Ranged(_)));
}

#[tokio::test]
async fn probe_asks_for_the_first_byte_and_signs() {
    let server = Mini::start(vec![reply(
        206,
        &[
            ("Content-Range", "bytes 0-0/1234"),
            ("ETag", "\"abc\""),
            ("Last-Modified", "Fri, 24 May 2013 00:00:00 GMT"),
            ("Content-Type", "image/jpeg"),
        ],
        "x",
    )])
    .await;
    let probe = source(Ok(CREDENTIAL))
        .probe(&server.request(LINK, true), &TcpLane)
        .await
        .unwrap();
    let item = &probe.items[0];
    assert!(probe.resumable);
    assert_eq!(item.name, "photo.jpg");
    assert_eq!(item.size, Some(1234));
    assert_eq!(item.modified, Some(1_369_353_600_000));
    assert_eq!(item.content_type.as_deref(), Some("image/jpeg"));
    let version = item.validator.as_ref().unwrap();
    assert_eq!((version.value.as_str(), version.strong), ("\"abc\"", true));
    assert_eq!(
        server.first_line(0),
        "GET /examplebucket/folder/photo.jpg HTTP/1.1"
    );
    assert_eq!(server.header(0, "range").as_deref(), Some("bytes=0-0"));
    assert_eq!(
        server.header(0, "host"),
        Some(format!("127.0.0.1:{}", server.port))
    );
    assert_eq!(
        server.header(0, "x-amz-date").as_deref(),
        Some("20130524T000000Z")
    );
    let authorization = server.header(0, "authorization").unwrap();
    assert!(
        authorization
            .contains("Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request")
    );
}

#[tokio::test]
async fn without_a_credential_the_request_is_anonymous() {
    let server = Mini::start(vec![reply(200, &[("ETag", "W/\"w\"")], "abcde")]).await;
    let probe = source(Ok(CREDENTIAL))
        .probe(&server.request(LINK, false), &TcpLane)
        .await
        .unwrap();
    assert!(!probe.resumable);
    assert_eq!(probe.items[0].size, Some(5));
    assert!(!probe.items[0].validator.as_ref().unwrap().strong);
    assert_eq!(server.header(0, "authorization"), None);
    assert!(server.header(0, "host").is_some());
}

#[tokio::test]
async fn an_answer_without_a_size_or_a_version_is_still_an_item() {
    let server = Mini::start(vec![reply(200, &[], "abc")]).await;
    let probe = source(Ok(CREDENTIAL))
        .probe(&server.request("s3://examplebucket/dir/", false), &TcpLane)
        .await
        .unwrap();
    assert_eq!(probe.items[0].name, "dir");
    assert_eq!(probe.items[0].size, Some(3));
    assert!(probe.items[0].validator.is_none() && probe.items[0].modified.is_none());
}

#[tokio::test]
async fn a_range_that_is_unclear_gives_no_size() {
    for value in ["garbage", "bytes 5/9"] {
        let headers = [("Content-Range", value), ("Last-Modified", "soon")];
        let server = Mini::start(vec![reply(206, &headers, "x")]).await;
        let probe = source(Ok(CREDENTIAL))
            .probe(&server.request(LINK, false), &TcpLane)
            .await
            .unwrap();
        assert_eq!((probe.items[0].size, probe.items[0].modified), (None, None));
    }
}

#[tokio::test]
async fn an_empty_object_has_no_first_byte() {
    let server = Mini::start(vec![reply(
        416,
        &[],
        "<Error><Code>InvalidRange</Code></Error>",
    )])
    .await;
    let probe = source(Ok(CREDENTIAL))
        .probe(&server.request(LINK, true), &TcpLane)
        .await
        .unwrap();
    assert_eq!(probe.items[0].size, Some(0));
    assert!(!probe.resumable);
}

/// The failure of a probe that is answered with `403` and this body.
async fn clock_failure(body: &str) -> xd_core::control::Failure {
    let server = Mini::start(vec![reply(403, &[], body)]).await;
    let request = server.request(LINK, true);
    match source(Ok(CREDENTIAL)).probe(&request, &TcpLane).await {
        Err(SourceError::Permanent(failure)) => failure,
        _ => panic!("not a permanent failure"),
    }
}

fn minutes(failure: &xd_core::control::Failure) -> Option<&str> {
    failure.values.get("minutes").map(String::as_str)
}

#[tokio::test]
async fn a_clock_that_is_wrong_by_an_hour_is_named() {
    let body = "<Error><Code>RequestTimeTooSkewed</Code><RequestTime>2013-05-24T00:00:00Z</RequestTime>\
                <ServerTime>2013-05-24T01:00:00Z</ServerTime><MaxAllowedSkewMilliseconds>900000</MaxAllowedSkewMilliseconds></Error>";
    let failure = clock_failure(body).await;
    assert_eq!(failure.code, "s3.clock");
    assert_eq!(minutes(&failure), Some("60"));
}

#[tokio::test]
async fn a_clock_error_without_times_uses_the_own_clock_or_no_number() {
    let own = "<Error><Code>RequestTimeTooSkewed</Code><ServerTime>2013-05-24T00:30:00Z</ServerTime></Error>";
    let none = "<Error><Code>RequestTimeTooSkewed</Code></Error>";
    let failure = clock_failure(own).await;
    assert_eq!(
        (failure.code.as_str(), minutes(&failure)),
        ("s3.clock", Some("30"))
    );
    let failure = clock_failure(none).await;
    assert_eq!(
        (failure.code.as_str(), minutes(&failure)),
        ("s3.clock", None)
    );
}

#[tokio::test]
async fn statuses_become_the_failures_they_mean() {
    let cases = [
        (reply(404, &[], ""), "source.missing"),
        (
            reply(403, &[], "<Error><Code>AccessDenied</Code></Error>"),
            "remote.denied",
        ),
        (reply(418, &[], ""), "source.refused"),
    ];
    for (answer, code) in cases {
        let server = Mini::start(vec![answer]).await;
        let error = source(Ok(CREDENTIAL))
            .probe(&server.request(LINK, true), &TcpLane)
            .await
            .err()
            .unwrap();
        assert_eq!(failure_code(error), code);
    }
}

#[tokio::test]
async fn a_busy_server_is_tried_again_later() {
    let server = Mini::start(vec![reply(503, &[("Retry-After", "7")], "")]).await;
    let error = source(Ok(CREDENTIAL))
        .probe(&server.request(LINK, true), &TcpLane)
        .await
        .err()
        .unwrap();
    assert!(matches!(
        error,
        SourceError::Transient {
            reason: xd_core::source::TransientReason::ServerBusy,
            retry_after_secs: Some(7),
        }
    ));
    let server = Mini::start(vec![reply(429, &[("Retry-After", "5")], "")]).await;
    let error = source(Ok(CREDENTIAL))
        .probe(&server.request(LINK, true), &TcpLane)
        .await
        .err()
        .unwrap();
    assert!(matches!(
        error,
        SourceError::Transient {
            reason: xd_core::source::TransientReason::ServerBusy,
            retry_after_secs: Some(5),
        }
    ));
    for header in [vec![("Retry-After", "é")], vec![]] {
        let server = Mini::start(vec![reply(503, &header, "")]).await;
        let error = source(Ok(CREDENTIAL))
            .probe(&server.request(LINK, true), &TcpLane)
            .await
            .err()
            .unwrap();
        assert!(matches!(
            error,
            SourceError::Transient {
                reason: xd_core::source::TransientReason::ServerBusy,
                retry_after_secs: None,
            }
        ));
    }
    let server = Mini::start(vec![reply(500, &[("Retry-After", "soon")], "")]).await;
    let error = source(Ok(CREDENTIAL))
        .probe(&server.request(LINK, true), &TcpLane)
        .await
        .err()
        .unwrap();
    assert!(matches!(
        error,
        SourceError::Transient {
            reason: xd_core::source::TransientReason::Interrupted,
            retry_after_secs: None,
        }
    ));
}

#[tokio::test]
async fn a_link_that_does_not_name_an_object_of_the_remote_is_refused() {
    let server = Mini::start(vec![reply(200, &[], "")]).await;
    for link in [
        "https://examplebucket/key",
        "s3://otherbucket/key",
        "s3://examplebucket/",
        "no link",
    ] {
        let error = source(Ok(CREDENTIAL))
            .probe(&server.request(link, true), &TcpLane)
            .await
            .err()
            .unwrap();
        assert_eq!(failure_code(error), "source.bad_link");
    }
}

#[tokio::test]
async fn a_remote_that_is_missing_or_wrong_is_refused() {
    let server = Mini::start(vec![reply(200, &[], "")]).await;
    let mut request = server.request(LINK, true);
    request
        .options
        .insert("remote".to_owned(), serde_json::json!({"region": 1}));
    let error = source(Ok(CREDENTIAL))
        .probe(&request, &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(failure_code(error), "s3.remote");
    request.options.clear();
    let error = source(Ok(CREDENTIAL))
        .probe(&request, &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(failure_code(error), "s3.remote");
    request.options.insert(
        "remote".to_owned(),
        serde_json::json!({"endpoint": "bad host", "region": "r", "bucket": "examplebucket"}),
    );
    let error = source(Ok(CREDENTIAL))
        .probe(&request, &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(failure_code(error), "s3.remote");
}

#[tokio::test]
async fn a_credential_that_cannot_be_used_is_refused() {
    let server = Mini::start(vec![reply(200, &[], "")]).await;
    let cases = [
        (Err(SecretError::Locked), "secrets.locked"),
        (Err(SecretError::Missing), "secrets.missing"),
        (Err(SecretError::Denied), "secrets.denied"),
        (Ok("no colon here"), "s3.credential"),
    ];
    for (vault, code) in cases {
        let error = source(vault)
            .probe(&server.request(LINK, true), &TcpLane)
            .await
            .err()
            .unwrap();
        assert_eq!(failure_code(error), code);
    }
}

#[tokio::test]
async fn a_lane_that_fails_or_a_server_that_breaks_is_tried_again() {
    let server = Mini::start(vec![Vec::new()]).await;
    let request = server.request(LINK, true);
    let error = source(Ok(CREDENTIAL))
        .probe(&request, &DeadLane)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, SourceError::Transient { .. }));
    let error = source(Ok(CREDENTIAL))
        .probe(&request, &TcpLane)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, SourceError::Transient { .. }));
}

#[tokio::test]
async fn a_refused_connection_is_permanent() {
    let server = Mini::start(vec![Vec::new()]).await;
    let request = server.request(LINK, true);
    let error = source(Ok(CREDENTIAL))
        .probe(&request, &RefusedLane)
        .await
        .err()
        .unwrap();
    assert_eq!(failure_code(error), "network.refused");
}
