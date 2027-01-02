//! The switch of the browser-like connection, and the rule for names and private addresses that
//! it shares with `connect`.
use async_trait::async_trait;
use serde_json::json;
use std::net::{IpAddr, Ipv4Addr};
use xd_core::{
    lane::{Endpoint, Lane, LaneError, Stream},
    source::{Purpose, Request},
};
use xd_net_kit::{
    BROWSER_LIKE_OPTION, is_browser_like, refuse_private_host, resolve, system_certificates,
};

struct Names(Option<Vec<IpAddr>>);

#[async_trait]
impl Lane for Names {
    fn id(&self) -> &str {
        "names"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(self.0.clone())
    }

    async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Refused)
    }
}

fn endpoint(host: &str) -> Endpoint {
    Endpoint {
        host: host.to_owned(),
        port: 443,
    }
}

fn with_option(value: Option<serde_json::Value>) -> Request {
    let mut request = Request::default();
    if let Some(value) = value {
        request
            .options
            .insert(BROWSER_LIKE_OPTION.to_owned(), value);
    }
    request
}

#[test]
fn the_option_is_read_only_when_it_is_the_json_true_ac1() {
    assert_eq!(BROWSER_LIKE_OPTION, "browser_like");
    assert!(is_browser_like(&with_option(Some(json!(true)))));
    assert!(!is_browser_like(&with_option(Some(json!(false)))));
    assert!(!is_browser_like(&with_option(Some(json!("true")))));
    assert!(!is_browser_like(&with_option(None)));
}

#[tokio::test]
async fn a_name_is_looked_up_through_the_lane_ac3() {
    let lane = Names(Some(vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))]));
    let found = resolve(&lane, &endpoint("example.test"), Purpose::Page).await;
    assert_eq!(
        found.unwrap(),
        vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))]
    );
}

#[tokio::test]
async fn a_lane_that_cannot_look_names_up_gives_no_address_ac3() {
    let found = resolve(&Names(None), &endpoint("example.test"), Purpose::User).await;
    assert!(found.unwrap().is_empty());
}

#[tokio::test]
async fn a_page_never_gets_a_private_address_ac3() {
    let lane = Names(Some(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]));
    let by_name = resolve(&lane, &endpoint("example.test"), Purpose::Page).await;
    assert_eq!(by_name.unwrap_err().code, "network.private_address");
    let literal = resolve(&lane, &endpoint("10.0.0.5"), Purpose::Page).await;
    assert_eq!(literal.unwrap_err().code, "network.private_address");
    let local = resolve(&lane, &endpoint("localhost"), Purpose::Page).await;
    assert_eq!(local.unwrap_err().code, "network.private_address");
}

#[tokio::test]
async fn a_user_may_reach_the_home_network_ac3() {
    let lane = Names(Some(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]));
    let found = resolve(&lane, &endpoint("localhost"), Purpose::User).await;
    assert_eq!(found.unwrap(), vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]);
}

#[test]
fn a_private_host_is_refused_for_a_page_only_ac3() {
    for host in ["localhost", "127.0.0.1", "192.168.1.2"] {
        assert_eq!(
            refuse_private_host(host, Purpose::Page).unwrap_err().code,
            "network.private_address"
        );
        assert!(refuse_private_host(host, Purpose::User).is_ok());
    }
    assert!(refuse_private_host("example.test", Purpose::Page).is_ok());
}

#[test]
fn the_certificates_of_the_system_are_der_bytes() {
    for certificate in system_certificates() {
        assert!(!certificate.is_empty());
    }
}
