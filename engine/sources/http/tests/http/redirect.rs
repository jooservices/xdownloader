use crate::common::{TcpLane, only_item, permanent, request};
use xd_core::source::{Request, Source};
use xd_source_http::HttpSource;
use xd_test_kit::{Act, FakeServer};

fn chain(server: &FakeServer, hops: usize) {
    for hop in 0..hops {
        let next = if hop + 1 == hops {
            "/dir/final%20name.bin".to_owned()
        } else {
            format!("/r{}", hop + 1)
        };
        server.script(&format!("/r{hop}"), vec![Act::Redirect(next)]);
    }
    server.file("/dir/final%20name.bin", 500);
}

#[tokio::test]
async fn five_redirects_end_at_the_file_ac2() {
    let server = FakeServer::start(1).await;
    chain(&server, 5);
    let req = request(&format!("{}/r0", server.url));
    let probe = HttpSource::new().probe(&req, &TcpLane).await.unwrap();
    let item = only_item(probe);
    assert_eq!(item.name, "final name.bin");
    assert_eq!(item.size, Some(500));
    assert_eq!(server.requests.lock().unwrap().len(), 6);
}

#[tokio::test]
async fn ten_redirects_still_end_at_the_file() {
    let server = FakeServer::start(1).await;
    chain(&server, 10);
    let req = request(&format!("{}/r0", server.url));
    assert!(HttpSource::new().probe(&req, &TcpLane).await.is_ok());
}

#[tokio::test]
async fn a_redirect_to_itself_ends_with_a_coded_failure_ac2() {
    let server = FakeServer::start(1).await;
    server.script("/loop", vec![Act::Redirect("/loop".to_owned())]);
    let req = request(&format!("{}/loop", server.url));
    let error = HttpSource::new().probe(&req, &TcpLane).await.err().unwrap();
    assert_eq!(permanent(error).code, "source.redirects");
    assert_eq!(server.requests.lock().unwrap().len(), 11);
}

#[tokio::test]
async fn a_redirect_to_a_broken_address_ends_with_a_coded_failure() {
    let server = FakeServer::start(1).await;
    server.script("/bad", vec![Act::Redirect("http://[::1".to_owned())]);
    let req = request(&format!("{}/bad", server.url));
    let error = HttpSource::new().probe(&req, &TcpLane).await.err().unwrap();
    assert_eq!(permanent(error).code, "source.redirects");
}

#[tokio::test]
async fn a_redirect_without_a_place_is_a_refusal() {
    let server = FakeServer::start(1).await;
    server.script("/nowhere", vec![Act::Status(302)]);
    let req = request(&format!("{}/nowhere", server.url));
    let error = HttpSource::new().probe(&req, &TcpLane).await.err().unwrap();
    let failure = permanent(error);
    assert_eq!(failure.code, "source.refused");
    assert_eq!(failure.values["status"], "302");
}

async fn method_after(status: u16, method: &str) -> Vec<String> {
    let server = FakeServer::start(1).await;
    server.script("/p", vec![Act::Status(status)]);
    server.headers("/p", &[("Location", "/q")]);
    server.file("/q", 10);
    let req = Request {
        method: method.to_owned(),
        ..request(&format!("{}/p", server.url))
    };
    HttpSource::new().probe(&req, &TcpLane).await.unwrap();
    let seen = server.requests.lock().unwrap();
    seen.iter()
        .map(|r| format!("{} {}", r.method, r.path))
        .collect()
}

#[tokio::test]
async fn a_form_sent_again_after_302_303_becomes_a_get() {
    for status in [301, 302, 303] {
        let seen = method_after(status, "POST").await;
        assert_eq!(seen, ["POST /p", "GET /q"], "{status}");
    }
}

#[tokio::test]
async fn a_form_sent_again_after_307_308_stays_a_post() {
    for status in [307, 308] {
        let seen = method_after(status, "POST").await;
        assert_eq!(seen, ["POST /p", "POST /q"], "{status}");
    }
}

#[tokio::test]
async fn a_get_stays_a_get_after_every_redirect() {
    for status in [301, 302, 303, 307, 308] {
        let seen = method_after(status, "GET").await;
        assert_eq!(seen, ["GET /p", "GET /q"], "{status}");
    }
}

#[tokio::test]
async fn secrets_leave_with_a_redirect_to_another_site_only() {
    let first = FakeServer::start(1).await;
    let second = FakeServer::start(1).await;
    second.file("/f", 10);
    first.script("/same", vec![Act::Redirect("/f".to_owned())]);
    first.file("/f", 10);
    first.script("/away", vec![Act::Redirect(format!("{}/f", second.url))]);
    let source = HttpSource::new();
    for path in ["/same", "/away"] {
        let mut req = request(&format!("{}{}", first.url, path));
        req.headers = vec![
            ("Cookie".into(), "a=1".into()),
            ("Authorization".into(), "Bearer x".into()),
            ("X-Keep".into(), "1".into()),
        ];
        source.probe(&req, &TcpLane).await.unwrap();
    }
    let has = |server: &FakeServer, index: usize, name: &str| {
        let seen = server.requests.lock().unwrap();
        seen[index]
            .headers
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case(name))
    };
    assert!(has(&first, 1, "Cookie"), "same site keeps the cookie");
    assert!(
        has(&first, 2, "Cookie"),
        "the first request of the second link has it"
    );
    assert_eq!(second.requests.lock().unwrap().len(), 1);
    assert!(!has(&second, 0, "Cookie"));
    assert!(!has(&second, 0, "Authorization"));
    assert!(has(&second, 0, "X-Keep"));
}
