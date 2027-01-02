//! What the browser-like connection takes from the lane: its address and its card, its names and
//! its rule for a page.
use crate::common::{BoundLane, collect, like_a_browser, only_item, open_with_lane, permanent};
use std::net::{IpAddr, Ipv4Addr};
use xd_core::{
    lane::Lane,
    source::{Purpose, Source},
};
use xd_source_http::HttpSource;
use xd_test_kit::FakeServer;

async fn server() -> FakeServer {
    let server = FakeServer::start(5).await;
    server.file("/a", 300);
    server
}

#[tokio::test]
async fn a_binding_with_an_address_is_the_address_of_the_socket_ac3() {
    let server = server().await;
    let lane = BoundLane::bound_to(IpAddr::V4(Ipv4Addr::LOCALHOST));
    let req = like_a_browser(&format!("{}/a", server.url));
    let item = only_item(HttpSource::new().probe(&req, &lane).await.unwrap());
    let opened = open_with_lane(&HttpSource::new(), &req, &item, 0..300, &lane).await;
    assert_eq!(collect(opened.unwrap()).await.len(), 300);
}

#[tokio::test]
async fn an_address_that_is_not_on_this_machine_is_a_network_error_and_nothing_is_sent_ac3() {
    let server = server().await;
    let lane = BoundLane::bound_to(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)));
    let req = like_a_browser(&format!("{}/a", server.url));
    let error = HttpSource::new().probe(&req, &lane).await.err().unwrap();
    assert!(
        matches!(error, xd_core::source::SourceError::Transient { .. }),
        "{error:?}"
    );
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_lane_without_a_binding_is_refused_and_nothing_is_sent_ac3() {
    let server = server().await;
    let mut lane = BoundLane::loopback();
    lane.binding = None;
    let req = like_a_browser(&format!("{}/a", server.url));
    let error = HttpSource::new().probe(&req, &lane).await.err().unwrap();
    assert_eq!(permanent(error).code, "network.refused");
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_direct_binding_of_no_card_is_not_refused_ac3() {
    let lane = BoundLane::loopback();
    let binding = lane.binding().unwrap();
    assert!(binding.device.is_none() && binding.address.is_none());
}

#[tokio::test]
async fn a_card_that_does_not_exist_is_a_network_error_or_refused_and_nothing_is_sent_ac3() {
    let server = server().await;
    let mut lane = BoundLane::loopback();
    lane.binding = Some((Some("xdl-no-such-card0".to_owned()), None));
    let req = like_a_browser(&format!("{}/a", server.url));
    let error = HttpSource::new().probe(&req, &lane).await.err().unwrap();
    // Linux, Android and macOS bind to the card and the connection fails; any other system
    // refuses a card by its name. Either way nothing reaches the server.
    let code = match error {
        xd_core::source::SourceError::Permanent(failure) => failure.code,
        xd_core::source::SourceError::Transient { .. } => "transient".to_owned(),
        other => panic!("{other:?}"),
    };
    assert!(
        ["transient", "network.refused"].contains(&code.as_str()),
        "{code}"
    );
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_page_never_reaches_the_home_network_but_the_user_does_ac3() {
    let server = server().await;
    let lane = BoundLane::loopback();
    let link = format!("{}/a", server.url);
    let mut page = like_a_browser(&link);
    page.purpose = Purpose::Page;
    let error = HttpSource::new().probe(&page, &lane).await.err().unwrap();
    assert_eq!(permanent(error).code, "network.private_address");
    assert!(server.requests.lock().unwrap().is_empty());

    let user = like_a_browser(&link);
    let item = only_item(HttpSource::new().probe(&user, &lane).await.unwrap());
    assert_eq!(item.size, Some(300));
}

#[tokio::test]
async fn a_name_that_the_lane_gives_a_private_address_is_refused_for_a_page_ac3() {
    let server = server().await;
    let port = server.url.rsplit(':').next().unwrap();
    let mut page = like_a_browser(&format!("http://files.test:{port}/a"));
    page.purpose = Purpose::Page;
    let error = HttpSource::new().probe(&page, &BoundLane::loopback()).await;
    assert_eq!(
        permanent(error.err().unwrap()).code,
        "network.private_address"
    );
    assert!(server.requests.lock().unwrap().is_empty());
}
