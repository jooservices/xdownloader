use crate::common::{Stub, TcpLane, permanent, request};
use std::sync::Arc;
use xd_core::source::{Fit, Item, Source, Transfer};
use xd_net_kit::Client;
use xd_source_webdav::WebDav;

fn webdav(stub: &Arc<Stub>) -> WebDav {
    WebDav::new(stub.clone(), Client::system())
}

fn item() -> Item {
    Item {
        name: "a".into(),
        size: None,
        validator: None,
        modified: None,
        content_type: None,
        digests: Vec::new(),
        mirrors: Vec::new(),
    }
}

#[test]
fn it_is_called_webdav_and_fits_only_its_own_links_exactly() {
    let source = webdav(&Arc::new(Stub::default()));
    assert_eq!(source.id(), "webdav");
    let fit = |link: &str| source.fit(&request(link));
    assert_eq!(fit("webdav://nas:8080/a"), Fit::Exact);
    assert_eq!(fit("webdavs://nas/a"), Fit::Exact);
    assert_eq!(fit("WEBDAV://nas/a"), Fit::Exact);
    assert_eq!(fit("https://nas/a"), Fit::No);
    assert_eq!(fit("not a link"), Fit::No);
}

#[tokio::test]
async fn a_probe_asks_http_for_the_plain_address() {
    let stub = Arc::new(Stub::default());
    let source = webdav(&stub);
    for link in [
        "webdav://nas:8080/dav/a%20b.zip?x=1",
        "webdavs://nas/dav/a.zip",
        "https://nas/dav/c.zip",
    ] {
        source.probe(&request(link), &TcpLane).await.unwrap();
    }
    assert_eq!(
        stub.seen(),
        [
            "http://nas:8080/dav/a%20b.zip?x=1",
            "https://nas/dav/a.zip",
            "https://nas/dav/c.zip"
        ]
    );
}

#[tokio::test]
async fn a_link_that_cannot_be_read_is_a_bad_link() {
    let source = webdav(&Arc::new(Stub::default()));
    for link in ["not a link", "webdav://a%zz/b"] {
        let error = source.probe(&request(link), &TcpLane).await.err().unwrap();
        assert_eq!(permanent(error), "source.bad_link");
    }
}

#[tokio::test]
async fn ranges_are_asked_for_the_plain_address_of_http() {
    let stub = Arc::new(Stub::default());
    let source = webdav(&stub);
    let Transfer::Ranged(ranged) = source.transfer() else {
        panic!("webdav is ranged");
    };
    let opened = ranged
        .open(&request("webdav://nas/a"), &item(), 5..9, &TcpLane)
        .await
        .unwrap();
    assert_eq!(opened.start, 5);
    assert_eq!(stub.seen(), ["http://nas/a"]);
}

#[tokio::test]
async fn a_source_of_http_that_runs_its_own_transfer_cannot_give_ranges() {
    let stub = Arc::new(Stub {
        managed: true,
        ..Stub::default()
    });
    let source = webdav(&stub);
    let Transfer::Ranged(ranged) = source.transfer() else {
        panic!("webdav is ranged");
    };
    let error = ranged
        .open(&request("webdav://nas/a"), &item(), 0..1, &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(permanent(error), "source.bad_link");
    assert!(stub.seen().is_empty());
}

#[tokio::test]
async fn ranges_of_a_link_that_cannot_be_read_are_a_bad_link() {
    let source = webdav(&Arc::new(Stub::default()));
    let Transfer::Ranged(ranged) = source.transfer() else {
        panic!("webdav is ranged");
    };
    let error = ranged
        .open(&request("not a link"), &item(), 0..1, &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(permanent(error), "source.bad_link");
}
