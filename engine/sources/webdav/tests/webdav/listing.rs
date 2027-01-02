use crate::common::{Stub, TcpLane, permanent, request};
use std::sync::Arc;
use xd_core::source::{Purpose, Request, SourceError};
use xd_net_kit::{Client, Listing, PAGE};
use xd_source_webdav::WebDav;
use xd_test_kit::{Act, FakeServer};

const FOLDER: &str = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">
<d:response><d:href>/dav/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/dav/Photos/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/dav/a.txt</d:href><d:propstat><d:prop><d:getcontentlength>12</d:getcontentlength><d:getlastmodified>Tue, 02 Jan 2024 03:04:05 GMT</d:getlastmodified></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;

fn webdav() -> WebDav {
    WebDav::new(Arc::new(Stub::default()), Client::system())
}

fn at(server: &FakeServer, scheme: &str) -> Request {
    let host = server.url.split_once("://").unwrap().1;
    request(&format!("{scheme}://{host}"))
}

async fn list(
    request: &Request,
    path: &str,
    after: Option<&str>,
) -> Result<(Vec<xd_net_kit::ListedEntry>, Option<String>), SourceError> {
    webdav().list(request, path, after, &TcpLane).await
}

async fn served(path: &str, act: Act) -> FakeServer {
    let fake = FakeServer::start(1).await;
    fake.script(path, vec![act]);
    fake
}

#[tokio::test]
async fn a_folder_is_asked_with_propfind_and_depth_1_and_its_entries_are_listed_ac1() {
    let server = served("/dav/", Act::Multistatus(FOLDER.to_owned())).await;
    let mut ask = at(&server, "webdav");
    ask.headers = vec![
        ("Authorization".into(), "Basic eDp5".into()),
        ("bad name".into(), "x".into()),
        ("X-Bad".into(), "line\nbreak".into()),
    ];
    let (entries, next) = list(&ask, "/dav/", None).await.unwrap();
    assert_eq!(next, None);
    let shown: Vec<_> = entries
        .iter()
        .map(|e| {
            (
                e.name.as_str(),
                e.path.as_str(),
                e.folder,
                e.size,
                e.modified,
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("Photos", "/dav/Photos", true, None, None),
            (
                "a.txt",
                "/dav/a.txt",
                false,
                Some(12),
                Some(1_704_164_645_000)
            ),
        ]
    );
    let seen = server.requests.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, "PROPFIND");
    let header = |name: &str| {
        seen[0]
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(header("depth"), Some("1"));
    assert_eq!(header("authorization"), Some("Basic eDp5"));
    assert!(
        header("content-type")
            .unwrap()
            .starts_with("application/xml")
    );
    assert_eq!(header("x-bad"), None);
}

#[tokio::test]
async fn a_path_is_written_with_a_slash_in_front_and_encoded() {
    let server = served("/my%20dav/%C3%A9/", Act::Multistatus(FOLDER.to_owned())).await;
    list(&at(&server, "webdav"), "my dav/é/", None)
        .await
        .unwrap();
    assert_eq!(server.requests.lock().unwrap()[0].path, "/my%20dav/%C3%A9/");
}

#[tokio::test]
async fn a_folder_of_many_entries_comes_in_pages() {
    let mut xml = String::from(r#"<d:multistatus xmlns:d="DAV:">"#);
    for number in 0..(PAGE + 5) {
        xml.push_str(&format!(
            "<d:response><d:href>/dav/f{number:04}</d:href></d:response>"
        ));
    }
    xml.push_str("</d:multistatus>");
    let server = served("/dav/", Act::Multistatus(xml)).await;
    let ask = at(&server, "webdav");
    let (first, next) = list(&ask, "/dav/", None).await.unwrap();
    assert_eq!(first.len(), PAGE);
    let cursor = next.unwrap();
    assert_eq!(cursor, format!("/dav/f{:04}", PAGE - 1));
    let (second, last) = list(&ask, "/dav/", Some(&cursor)).await.unwrap();
    assert_eq!(second.len(), 5);
    assert_eq!(last, None);
}

#[tokio::test]
async fn a_wrong_password_asks_for_a_sign_in_ac2() {
    let server = served("/dav/", Act::Status(401)).await;
    let error = list(&at(&server, "webdav"), "/dav/", None)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, SourceError::AuthRequired));
}

#[tokio::test]
async fn other_answers_are_told_apart() {
    for (act, code) in [
        (Act::Status(403), "remote.denied"),
        (Act::Status(404), "source.missing"),
        (Act::Status(410), "source.missing"),
        (Act::Status(500), "source.refused"),
        (Act::Multistatus("<a></b>".into()), "source.bad_response"),
    ] {
        let server = served("/dav/", act).await;
        let error = list(&at(&server, "webdav"), "/dav/", None)
            .await
            .err()
            .unwrap();
        assert_eq!(permanent(error), code);
    }
}

#[tokio::test]
async fn a_busy_server_is_transient_with_the_wait_it_asked_for() {
    for (act, wait) in [
        (
            Act::RetryAfter {
                status: 429,
                seconds: 7,
            },
            Some(7),
        ),
        (Act::Status(503), None),
        (
            Act::RetryAfter {
                status: 503,
                seconds: 0,
            },
            Some(0),
        ),
    ] {
        let server = served("/dav/", act).await;
        let error = list(&at(&server, "webdav"), "/dav/", None)
            .await
            .err()
            .unwrap();
        assert!(matches!(
            error,
            SourceError::Transient {
                reason: xd_core::source::TransientReason::ServerBusy,
                retry_after_secs,
            } if retry_after_secs == wait
        ));
    }
}

#[tokio::test]
async fn an_answer_that_is_too_big_is_a_bad_response() {
    let mut xml = String::from("<d:multistatus xmlns:d=\"DAV:\">");
    xml.push_str(&" ".repeat(16 * 1024 * 1024 + 1));
    xml.push_str("</d:multistatus>");
    let server = served("/dav/", Act::Multistatus(xml)).await;
    let error = list(&at(&server, "webdav"), "/dav/", None)
        .await
        .err()
        .unwrap();
    assert_eq!(permanent(error), "source.bad_response");
}

#[tokio::test]
async fn webdavs_goes_over_tls() {
    let server = FakeServer::start_tls(1).await;
    server.script("/dav/", vec![Act::Multistatus(FOLDER.to_owned())]);
    let client = Client::trusting(&server.certificate().unwrap()).unwrap();
    let source = WebDav::new(Arc::new(Stub::default()), client);
    let (entries, _) = source
        .list(&at(&server, "webdavs"), "/dav/", None, &TcpLane)
        .await
        .unwrap();
    assert_eq!(entries.len(), 2);
}

#[tokio::test]
async fn a_page_may_not_list_the_home_network() {
    let server = served("/dav/", Act::Multistatus(FOLDER.to_owned())).await;
    let ask = Request {
        purpose: Purpose::Page,
        ..at(&server, "webdav")
    };
    let error = list(&ask, "/dav/", None).await.err().unwrap();
    assert_eq!(permanent(error), "network.private_address");
}

#[tokio::test]
async fn a_link_that_cannot_be_read_is_a_bad_link() {
    let error = list(&request("not a link"), "/dav/", None)
        .await
        .err()
        .unwrap();
    assert_eq!(permanent(error), "source.bad_link");
}
