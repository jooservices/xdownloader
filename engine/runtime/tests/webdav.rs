//! The WebDAV source on top of the source of HTTP, as the runtime puts them together: the shared
//! suite of sources, and the listing of a folder.
use std::sync::Arc;
use xd_core::{lane::Lane, source::Request};
use xd_net_kit::{Client, Listing};
use xd_source_http::HttpSource;
use xd_source_webdav::WebDav;
use xd_test_kit::{Act, FakeServer, source_suite};

fn webdav() -> Arc<WebDav> {
    Arc::new(WebDav::new(Arc::new(HttpSource::new()), Client::system()))
}

#[tokio::test]
async fn the_shared_suite_of_sources_passes_for_webdav_ac1() {
    source_suite(|_| webdav()).await;
}

#[tokio::test]
async fn a_folder_is_listed_through_the_lane_ac1() {
    let server = FakeServer::start(1).await;
    let xml = r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/a.txt</d:href>
        <d:propstat><d:prop><d:getcontentlength>3</d:getcontentlength></d:prop>
        <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;
    server.script("/dav/", vec![Act::Multistatus(xml.to_owned())]);
    let host = server.url.split_once("://").unwrap().1;
    let request = Request {
        link: format!("webdav://{host}"),
        ..Request::default()
    };
    let lane = xd_lane_direct::DirectLane;
    let lane: &dyn Lane = &lane;
    let (entries, next) = webdav().list(&request, "/dav/", None, lane).await.unwrap();
    assert_eq!(next, None);
    assert_eq!(entries[0].path, "/dav/a.txt");
    assert_eq!(entries[0].size, Some(3));
}
