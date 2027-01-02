use crate::common::{FailLane, MapLane, TcpLane, only_item, permanent, request};
use tokio::net::TcpListener;
use xd_core::{
    lane::LaneError,
    source::{Fit, Probe, Purpose, Request, Source, SourceError, Transfer},
};
use xd_source_http::HttpSource;
use xd_test_kit::{Act, FakeServer};

async fn probe_of(server: &FakeServer, path: &str) -> Result<Probe, SourceError> {
    let req = request(&format!("{}{}", server.url, path));
    HttpSource::new().probe(&req, &TcpLane).await
}

fn header_of(server: &FakeServer, name: &str) -> Option<String> {
    let seen = server.requests.lock().unwrap();
    seen[0]
        .headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
}

#[tokio::test]
async fn probe_reads_name_size_and_resume_ac1() {
    let server = FakeServer::start(1).await;
    server.file("/a", 1000);
    server.headers(
        "/a",
        &[("Content-Disposition", "attachment; filename=\"bài 1.pdf\"")],
    );
    let probe = probe_of(&server, "/a").await.unwrap();
    assert!(probe.resumable);
    let item = only_item(probe);
    assert_eq!(item.name, "bài 1.pdf");
    assert_eq!(item.size, Some(1000));
    assert!(item.mirrors.is_empty());
    assert!(item.digests.is_empty());
    let seen = server.requests.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].range, Some(0..1));
}

#[tokio::test]
async fn probe_reads_the_encoded_name_ac1() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    server.headers(
        "/a",
        &[(
            "Content-Disposition",
            "attachment; filename=\"plain.pdf\"; filename*=UTF-8''b%C3%A0i%201.pdf",
        )],
    );
    let item = only_item(probe_of(&server, "/a").await.unwrap());
    assert_eq!(item.name, "bài 1.pdf");
}

#[tokio::test]
async fn probe_reads_date_type_and_strong_version() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    server.headers(
        "/a",
        &[
            ("ETag", "\"abc\""),
            ("Last-Modified", "Sun, 06 Nov 1994 08:49:37 GMT"),
            ("Content-Type", "application/pdf"),
        ],
    );
    let item = only_item(probe_of(&server, "/a").await.unwrap());
    let validator = item.validator.unwrap();
    assert_eq!(validator.value, "\"abc\"");
    assert!(validator.strong);
    assert_eq!(item.modified, Some(784_111_777_000));
    assert_eq!(item.content_type.as_deref(), Some("application/pdf"));
}

#[tokio::test]
async fn probe_reads_a_weak_version_the_date_version_and_no_version() {
    let server = FakeServer::start(1).await;
    server.file("/weak", 10);
    server.headers("/weak", &[("ETag", "W/\"x\"")]);
    server.file("/date", 10);
    server.headers(
        "/date",
        &[("Last-Modified", "Sun, 06 Nov 1994 08:49:37 GMT")],
    );
    server.file("/bare", 10);
    server.headers("/bare", &[("Last-Modified", "yesterday")]);
    let weak = only_item(probe_of(&server, "/weak").await.unwrap());
    let weak = weak.validator.unwrap();
    assert_eq!(weak.value, "W/\"x\"");
    assert!(!weak.strong);
    let date = only_item(probe_of(&server, "/date").await.unwrap());
    let date = date.validator.unwrap();
    assert_eq!(date.value, "Sun, 06 Nov 1994 08:49:37 GMT");
    assert!(!date.strong);
    let bare = only_item(probe_of(&server, "/bare").await.unwrap());
    assert_eq!(bare.modified, None);
    assert_eq!(bare.content_type, None);
    assert_eq!(bare.validator.unwrap().value, "yesterday");
}

#[tokio::test]
async fn probe_without_any_version_has_none() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let item = only_item(probe_of(&server, "/a").await.unwrap());
    assert!(item.validator.is_none());
    assert_eq!(item.name, "a");
}

#[tokio::test]
async fn probe_sends_the_headers_of_the_request_and_its_own() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let mut req = request(&format!("{}/a", server.url));
    req.headers = vec![
        ("Cookie".into(), "session=1".into()),
        ("Range".into(), "bytes=5-".into()),
        ("Accept-Encoding".into(), "gzip".into()),
        ("bad name".into(), "x".into()),
        ("X-Bad".into(), "line\nbreak".into()),
        ("User-Agent".into(), "tester".into()),
    ];
    HttpSource::new().probe(&req, &TcpLane).await.unwrap();
    assert_eq!(header_of(&server, "Cookie").as_deref(), Some("session=1"));
    assert_eq!(
        header_of(&server, "Accept-Encoding").as_deref(),
        Some("identity")
    );
    assert_eq!(header_of(&server, "User-Agent").as_deref(), Some("tester"));
    assert_eq!(header_of(&server, "Range").as_deref(), Some("bytes=0-0"));
    assert!(header_of(&server, "bad name").is_none());
    assert!(header_of(&server, "X-Bad").is_none());
}

#[tokio::test]
async fn probe_names_itself_when_the_request_has_no_user_agent() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    probe_of(&server, "/a").await.unwrap();
    let agent = header_of(&server, "User-Agent").unwrap();
    assert!(agent.starts_with("xdownloader/"));
}

#[tokio::test]
async fn probe_names_the_file_download_when_nothing_else_is_known() {
    let server = FakeServer::start(1).await;
    server.file("/", 10);
    let item = only_item(probe_of(&server, "/").await.unwrap());
    assert_eq!(item.name, "download");
}

#[tokio::test]
async fn ac2_probe_of_a_server_that_ignores_ranges_reads_the_whole_size_and_disables_resume() {
    let server = FakeServer::start(1).await;
    server.file("/a", 50);
    server.script("/a", vec![Act::IgnoreRange]);
    let probe = probe_of(&server, "/a").await.unwrap();
    assert!(!probe.resumable);
    assert_eq!(only_item(probe).size, Some(50));
}

#[tokio::test]
async fn probe_of_a_server_without_ranges_is_not_resumable() {
    let server = FakeServer::start(1).await;
    server.file("/a", 50);
    server.script("/a", vec![Act::HtmlPage]);
    let probe = probe_of(&server, "/a").await.unwrap();
    assert!(!probe.resumable);
    let item = only_item(probe);
    assert_eq!(item.size, Some(40));
    assert_eq!(item.content_type.as_deref(), Some("text/html"));
}

#[tokio::test]
async fn probe_of_an_empty_file_reads_size_zero() {
    let server = FakeServer::start(1).await;
    server.file("/e", 0);
    let probe = probe_of(&server, "/e").await.unwrap();
    assert!(!probe.resumable);
    assert_eq!(only_item(probe).size, Some(0));
}

#[tokio::test]
async fn probe_of_a_partial_answer_with_a_bad_range_fails() {
    let server = FakeServer::start(1).await;
    server.script("/none", vec![Act::Status(206)]);
    server.script("/bad", vec![Act::Status(206)]);
    server.headers("/bad", &[("Content-Range", "bytes oops")]);
    server.script("/late", vec![Act::Status(206)]);
    server.headers("/late", &[("Content-Range", "bytes 5-9/10")]);
    for path in ["/none", "/bad", "/late"] {
        let failure = permanent(probe_of(&server, path).await.err().unwrap());
        assert_eq!(failure.code, "source.bad_response", "{path}");
    }
}

#[tokio::test]
async fn probe_of_an_unsatisfied_range_that_is_not_about_size_is_refused() {
    let server = FakeServer::start(1).await;
    server.script("/a", vec![Act::Status(416)]);
    server.headers("/a", &[("Content-Range", "bytes 1-2/3")]);
    let failure = permanent(probe_of(&server, "/a").await.err().unwrap());
    assert_eq!(failure.code, "source.refused");
}

#[tokio::test]
async fn probe_sends_the_query_of_the_link() {
    let server = FakeServer::start(1).await;
    server.file("/a?token=1&x=2", 10);
    let item = only_item(probe_of(&server, "/a?token=1&x=2").await.unwrap());
    assert_eq!(item.name, "a");
    assert_eq!(item.size, Some(10));
}

#[tokio::test]
async fn probe_of_a_secure_link_with_a_bad_name_fails_before_connecting() {
    let server = FakeServer::start(1).await;
    let secure = request("https://-bad-.example/a");
    let error = HttpSource::new()
        .probe(&secure, &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(permanent(error).code, "source.bad_link");
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn probe_asks_with_get_when_the_method_is_not_a_method() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let req = Request {
        method: "not a method".into(),
        ..request(&format!("{}/a", server.url))
    };
    HttpSource::new().probe(&req, &TcpLane).await.unwrap();
    assert_eq!(server.requests.lock().unwrap()[0].method, "GET");
}

#[tokio::test]
async fn probe_of_a_partial_answer_without_total_has_no_size() {
    let server = FakeServer::start(1).await;
    server.script("/a", vec![Act::Status(206)]);
    server.headers("/a", &[("Content-Range", "bytes 0-0/*")]);
    let probe = probe_of(&server, "/a").await.unwrap();
    assert!(probe.resumable);
    assert_eq!(only_item(probe).size, None);
}

#[tokio::test]
async fn probe_maps_the_status_of_the_server() {
    let server = FakeServer::start(1).await;
    for status in [401, 404, 410, 429, 503, 500, 403, 304, 416] {
        server.script(&format!("/s{status}"), vec![Act::Status(status)]);
    }
    let sign_in = probe_of(&server, "/s401").await.err().unwrap();
    assert!(matches!(sign_in, SourceError::AuthRequired));
    for path in ["/s404", "/s410"] {
        let failure = permanent(probe_of(&server, path).await.err().unwrap());
        assert_eq!(failure.code, "source.missing", "{path}");
    }
    for path in ["/s429", "/s503"] {
        let error = probe_of(&server, path).await.err().unwrap();
        assert!(
            matches!(
                error,
                SourceError::Transient {
                    reason: xd_core::source::TransientReason::ServerBusy,
                    retry_after_secs: None,
                }
            ),
            "{path}"
        );
    }
    for (path, status) in [
        ("/s500", "500"),
        ("/s403", "403"),
        ("/s304", "304"),
        ("/s416", "416"),
    ] {
        let failure = permanent(probe_of(&server, path).await.err().unwrap());
        assert_eq!(failure.code, "source.refused", "{path}");
        assert_eq!(failure.values["status"], status);
    }
}

#[tokio::test]
async fn probe_reads_the_wait_the_server_asks_for() {
    let server = FakeServer::start(1).await;
    server.script(
        "/n",
        vec![Act::RetryAfter {
            status: 429,
            seconds: 7,
        }],
    );
    server.script("/past", vec![Act::Status(503)]);
    server.headers("/past", &[("Retry-After", "Sun, 06 Nov 1994 08:49:37 GMT")]);
    server.script("/future", vec![Act::Status(503)]);
    server.headers(
        "/future",
        &[("Retry-After", "Fri, 31 Dec 9999 23:59:59 GMT")],
    );
    server.script("/junk", vec![Act::Status(503)]);
    server.headers("/junk", &[("Retry-After", "soon")]);
    let waits = [("/n", Some(7)), ("/past", Some(0)), ("/junk", None)];
    for (path, expected) in waits {
        match probe_of(&server, path).await.err().unwrap() {
            SourceError::Transient {
                retry_after_secs, ..
            } => {
                assert_eq!(retry_after_secs, expected, "{path}");
            }
            other => panic!("{path}: {other:?}"),
        }
    }
    match probe_of(&server, "/future").await.err().unwrap() {
        SourceError::Transient {
            retry_after_secs, ..
        } => {
            assert!(retry_after_secs.unwrap() > 1_000_000_000);
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn probe_of_a_connection_that_breaks_is_transient() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let closer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        drop(stream);
    });
    let req = request(&format!("http://127.0.0.1:{port}/a"));
    let error = HttpSource::new().probe(&req, &TcpLane).await.err().unwrap();
    closer.await.unwrap();
    assert!(matches!(
        error,
        SourceError::Transient {
            reason: xd_core::source::TransientReason::Interrupted,
            retry_after_secs: None,
        }
    ));
}

#[tokio::test]
async fn probe_of_a_lane_that_cannot_connect() {
    let req = request("http://127.0.0.1:9/a");
    let source = HttpSource::new();
    let error = source
        .probe(&req, &FailLane(LaneError::Unreachable))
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
    for (lane_error, code) in [
        (LaneError::Refused, "network.refused"),
        (LaneError::QuotaUsed, "lane.quota_used"),
    ] {
        let error = source
            .probe(&req, &FailLane(lane_error))
            .await
            .err()
            .unwrap();
        assert_eq!(permanent(error).code, code);
    }
}

#[tokio::test]
async fn probe_of_a_page_link_to_the_home_network_is_refused() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let mut req = request(&format!("{}/a", server.url));
    req.purpose = Purpose::Page;
    let error = HttpSource::new().probe(&req, &TcpLane).await.err().unwrap();
    assert_eq!(permanent(error).code, "network.private_address");
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn probe_of_a_link_that_is_not_an_address_fails() {
    let source = HttpSource::new();
    for link in ["not a link", "ftp://host/file", "mailto:me@example.org"] {
        let error = source.probe(&request(link), &TcpLane).await.err().unwrap();
        assert_eq!(permanent(error).code, "source.bad_link", "{link}");
    }
}

#[tokio::test]
async fn probe_tells_the_server_the_name_and_port_of_the_link() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    let lane = MapLane::new(server.url.rsplit(':').next().unwrap().parse().unwrap());
    let source = HttpSource::new();
    for (link, host, port, sent) in [
        (
            "http://files.example/a",
            "files.example",
            80,
            "files.example",
        ),
        (
            "http://files.example:8080/a",
            "files.example",
            8080,
            "files.example:8080",
        ),
        ("http://[::1]:8080/a", "::1", 8080, "[::1]:8080"),
        ("http://10.1.2.3:81/a", "10.1.2.3", 81, "10.1.2.3:81"),
    ] {
        source.probe(&request(link), &lane).await.unwrap();
        let seen = lane.seen.lock().unwrap().last().cloned().unwrap();
        assert_eq!((seen.host.as_str(), seen.port), (host, port), "{link}");
        let requests = server.requests.lock().unwrap();
        let sent_host = requests
            .last()
            .unwrap()
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("host"));
        assert_eq!(sent_host.map(|(_, v)| v.as_str()), Some(sent), "{link}");
    }
}

#[tokio::test]
async fn the_source_knows_its_links_and_how_it_loads() {
    let source = HttpSource::default();
    assert_eq!(source.id(), "http");
    for (link, fit) in [
        ("http://example.org/a", Fit::Generic),
        ("https://example.org/a", Fit::Generic),
        ("HTTPS://EXAMPLE.ORG/A", Fit::Generic),
        ("ftp://example.org/a", Fit::No),
        ("magnet:?xt=urn:btih:1", Fit::No),
        ("example.org/a", Fit::No),
        ("", Fit::No),
    ] {
        assert_eq!(source.fit(&request(link)), fit, "{link}");
    }
    assert!(matches!(source.transfer(), Transfer::Ranged(_)));
    let page = Request {
        purpose: Purpose::Page,
        ..request("http://example.org")
    };
    assert_eq!(source.fit(&page), Fit::Generic);
}

#[tokio::test]
async fn probe_does_not_wait_for_the_body() {
    let server = FakeServer::start(1).await;
    server.file("/a", 10);
    server.script("/a", vec![Act::CutAfter(0)]);
    assert!(probe_of(&server, "/a").await.is_ok());
}
