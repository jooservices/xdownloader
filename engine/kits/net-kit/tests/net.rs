use async_trait::async_trait;
use std::{collections::HashMap, net::IpAddr, sync::Mutex, time::Duration};
use tokio::io::DuplexStream;
use url::Url;
use xd_core::{
    control::Failure,
    lane::{Binding, Endpoint, Lane, LaneError, Stream},
    source::Purpose,
};
use xd_net_kit::{bind_udp, connect, next_hop};

struct TestLane {
    answers: HashMap<String, Option<Vec<IpAddr>>>,
    lookups: Mutex<Vec<String>>,
    connects: Mutex<Vec<Endpoint>>,
    silent: Option<IpAddr>,
    lookup_failure: Option<TestFailure>,
    connect_failure: Option<TestFailure>,
}

#[derive(Clone, Copy)]
enum TestFailure {
    Unreachable,
    Refused,
    QuotaUsed,
}

impl TestFailure {
    fn lane_error(self) -> LaneError {
        match self {
            Self::Unreachable => LaneError::Unreachable,
            Self::Refused => LaneError::Refused,
            Self::QuotaUsed => LaneError::QuotaUsed,
        }
    }
}

impl TestLane {
    fn new(answers: impl IntoIterator<Item = (String, Option<Vec<IpAddr>>)>) -> Self {
        Self {
            answers: answers.into_iter().collect(),
            lookups: Mutex::new(Vec::new()),
            connects: Mutex::new(Vec::new()),
            silent: None,
            lookup_failure: None,
            connect_failure: None,
        }
    }

    fn with_silent(mut self, address: IpAddr) -> Self {
        self.silent = Some(address);
        self
    }

    fn with_lookup_failure(mut self, failure: TestFailure) -> Self {
        self.lookup_failure = Some(failure);
        self
    }

    fn with_connect_failure(mut self, failure: TestFailure) -> Self {
        self.connect_failure = Some(failure);
        self
    }
}

#[async_trait]
impl Lane for TestLane {
    fn id(&self) -> &str {
        "test"
    }

    async fn lookup(&self, host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        self.lookups.lock().unwrap().push(host.to_owned());
        if let Some(failure) = self.lookup_failure {
            return Err(failure.lane_error());
        }
        Ok(self.answers.get(host).cloned().flatten())
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        self.connects.lock().unwrap().push(to.clone());
        if let Some(failure) = self.connect_failure {
            return Err(failure.lane_error());
        }
        if self
            .silent
            .is_some_and(|address| to.host.parse::<IpAddr>() == Ok(address))
        {
            std::future::pending::<()>().await;
        }
        let (stream, _peer): (DuplexStream, DuplexStream) = tokio::io::duplex(8);
        Ok(Box::new(stream))
    }
}

fn ip(value: &str) -> IpAddr {
    value.parse().unwrap()
}

fn answers(host: &str, addresses: &[&str]) -> (String, Option<Vec<IpAddr>>) {
    (
        host.to_owned(),
        Some(addresses.iter().map(|address| ip(address)).collect()),
    )
}

#[tokio::test]
async fn connects_to_the_checked_answer_after_one_lookup() {
    let lane = TestLane::new([answers("example.test", &["203.0.113.5", "127.0.0.1"])]);
    let endpoint = Endpoint {
        host: "example.test".to_owned(),
        port: 443,
    };

    connect(&lane, &endpoint, Purpose::Page).await.unwrap();

    assert_eq!(*lane.lookups.lock().unwrap(), ["example.test"]);
    assert_eq!(
        *lane.connects.lock().unwrap(),
        [Endpoint {
            host: "203.0.113.5".to_owned(),
            port: 443
        }]
    );
}

#[tokio::test]
async fn refuses_private_answers_for_pages_and_allows_them_for_users() {
    for address in [
        "127.0.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "::1",
        "::ffff:10.0.0.1",
    ] {
        let lane = TestLane::new([answers("private.test", &[address])]);
        let endpoint = Endpoint {
            host: "private.test".to_owned(),
            port: 80,
        };

        let failure = match connect(&lane, &endpoint, Purpose::Page).await {
            Err(failure) => failure,
            Ok(_) => panic!("private page address was accepted: {address}"),
        };
        assert_eq!(failure.code, "network.private_address", "{address}");
        assert!(lane.connects.lock().unwrap().is_empty(), "{address}");

        connect(&lane, &endpoint, Purpose::User).await.unwrap();
        assert_eq!(lane.connects.lock().unwrap().len(), 1, "{address}");
    }
}

#[test]
fn redirect_drops_private_headers_only_when_origin_changes() {
    let from = Url::parse("https://a.com/x").unwrap();
    let headers = vec![
        ("Cookie".to_owned(), "session".to_owned()),
        ("Accept".to_owned(), "application/octet-stream".to_owned()),
        ("Authorization".to_owned(), "Bearer token".to_owned()),
        ("Proxy-Authorization".to_owned(), "Basic token".to_owned()),
    ];

    let (other, other_headers) = next_hop(&from, "https://b.com/y", &headers, 0).unwrap();
    assert_eq!(other.as_str(), "https://b.com/y");
    assert_eq!(
        other_headers,
        [("Accept".to_owned(), "application/octet-stream".to_owned())]
    );

    let (same, same_headers) = next_hop(&from, "/y", &headers, 0).unwrap();
    assert_eq!(same.as_str(), "https://a.com/y");
    assert_eq!(same_headers, headers);
}

#[test]
fn redirect_limit_returns_the_stable_failure_code() {
    let from = Url::parse("https://a.com/x").unwrap();
    let failure: Failure = next_hop(&from, "/y", &[], 10).unwrap_err();

    assert_eq!(failure.code, "source.redirects");
}

#[test]
fn udp_socket_uses_the_lane_address_and_rejects_another_address_family() {
    let binding = Binding {
        device: None,
        address: Some(ip("127.0.0.1")),
    };
    let socket = bind_udp(&binding, ip("127.0.0.1")).unwrap();
    assert_eq!(socket.local_addr().unwrap().ip(), ip("127.0.0.1"));
    assert!(bind_udp(&binding, ip("::1")).is_err());
    let empty_device = Binding {
        device: Some(String::new()),
        address: None,
    };
    assert!(bind_udp(&empty_device, ip("127.0.0.1")).is_err());
}

// The clock is controlled: the one second is the stagger of the library, not the speed of the machine.
#[tokio::test(start_paused = true)]
async fn starts_the_next_address_while_the_first_is_silent() {
    let lane = TestLane::new([answers("example.test", &["192.0.2.1", "127.0.0.1"])])
        .with_silent(ip("192.0.2.1"));
    let endpoint = Endpoint {
        host: "example.test".to_owned(),
        port: 80,
    };

    tokio::time::timeout(
        Duration::from_secs(1),
        connect(&lane, &endpoint, Purpose::User),
    )
    .await
    .expect("second address should win within one second")
    .unwrap();

    assert_eq!(lane.connects.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn refuses_literal_private_addresses_without_lane_lookup() {
    let lane = TestLane::new([]);
    let endpoint = Endpoint {
        host: "localhost".to_owned(),
        port: 80,
    };

    let failure = match connect(&lane, &endpoint, Purpose::Page).await {
        Err(failure) => failure,
        Ok(_) => panic!("localhost was accepted for a page"),
    };

    assert_eq!(failure.code, "network.private_address");
    assert!(lane.lookups.lock().unwrap().is_empty());
    assert!(lane.connects.lock().unwrap().is_empty());
}

#[test]
fn classifies_private_address_ranges_and_public_addresses() {
    for address in [
        "0.0.0.0",
        "10.0.0.1",
        "100.64.0.1",
        "100.127.255.254",
        "127.0.0.1",
        "169.254.1.1",
        "172.16.0.1",
        "192.168.1.1",
        "224.0.0.1",
        "::",
        "::1",
        "fc00::1",
        "fe80::1",
        "ff02::1",
        "::ffff:10.0.0.1",
    ] {
        assert!(xd_net_kit::is_private(ip(address)), "{address}");
    }
    for address in [
        "8.8.8.8",
        "100.63.255.255",
        "100.128.0.1",
        "192.0.2.1",
        "2001:db8::1",
        "::ffff:203.0.113.5",
    ] {
        assert!(!xd_net_kit::is_private(ip(address)), "{address}");
    }
}

#[tokio::test]
async fn maps_empty_answers_and_lane_errors() {
    let empty = TestLane::new([("empty.test".to_owned(), Some(Vec::new()))]);
    let endpoint = Endpoint {
        host: "empty.test".to_owned(),
        port: 80,
    };
    let failure = match connect(&empty, &endpoint, Purpose::User).await {
        Err(failure) => failure,
        Ok(_) => panic!("empty DNS answer was accepted"),
    };
    assert_eq!(failure.code, "network.unreachable");

    for (source, expected) in [
        (TestFailure::Unreachable, "network.unreachable"),
        (TestFailure::Refused, "network.refused"),
        (TestFailure::QuotaUsed, "lane.quota_used"),
    ] {
        let lane = TestLane::new([]).with_lookup_failure(source);
        let failure = match connect(&lane, &endpoint, Purpose::User).await {
            Err(failure) => failure,
            Ok(_) => panic!("lookup failure was accepted"),
        };
        assert_eq!(failure.code, expected);
    }

    let lane = TestLane::new([("example.test".to_owned(), None)])
        .with_connect_failure(TestFailure::Refused);
    let endpoint = Endpoint {
        host: "example.test".to_owned(),
        port: 80,
    };
    let failure = match connect(&lane, &endpoint, Purpose::User).await {
        Err(failure) => failure,
        Ok(_) => panic!("connection failure was accepted"),
    };
    assert_eq!(failure.code, "network.refused");
}

#[tokio::test]
async fn connects_by_remote_name_and_refuses_localhost_for_pages() {
    let lane = TestLane::new([("remote.test".to_owned(), None)]);
    let endpoint = Endpoint {
        host: "remote.test".to_owned(),
        port: 443,
    };
    connect(&lane, &endpoint, Purpose::Page).await.unwrap();
    assert_eq!(lane.connects.lock().unwrap()[0].host, "remote.test");

    for host in ["localhost", "LOCALHOST."] {
        let lane = TestLane::new([]);
        let endpoint = Endpoint {
            host: host.to_owned(),
            port: 80,
        };
        let failure = match connect(&lane, &endpoint, Purpose::Page).await {
            Err(failure) => failure,
            Ok(_) => panic!("localhost was accepted"),
        };
        assert_eq!(failure.code, "network.private_address");
        assert!(lane.lookups.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn connects_to_a_literal_address_and_reports_an_exhausted_race() {
    let endpoint = Endpoint {
        host: "203.0.113.7".to_owned(),
        port: 443,
    };
    let lane = TestLane::new([]);
    connect(&lane, &endpoint, Purpose::Page).await.unwrap();
    assert!(lane.lookups.lock().unwrap().is_empty());
    assert_eq!(lane.connects.lock().unwrap()[0].host, "203.0.113.7");

    let lane = TestLane::new([]).with_connect_failure(TestFailure::Unreachable);
    let failure = match connect(&lane, &endpoint, Purpose::User).await {
        Err(failure) => failure,
        Ok(_) => panic!("failed address was accepted"),
    };
    assert_eq!(failure.code, "network.unreachable");

    let lane = TestLane::new([answers("race.test", &["203.0.113.7", "203.0.113.8"])])
        .with_connect_failure(TestFailure::Unreachable);
    let endpoint = Endpoint {
        host: "race.test".to_owned(),
        port: 443,
    };
    let failure = match connect(&lane, &endpoint, Purpose::User).await {
        Err(failure) => failure,
        Ok(_) => panic!("exhausted address race was accepted"),
    };
    assert_eq!(failure.code, "network.unreachable");
}

#[test]
fn rejects_invalid_redirect_locations_and_drops_each_credential_header() {
    let from = Url::parse("https://a.com/x").unwrap();
    assert_eq!(
        next_hop(&from, "http://[", &[], 0).unwrap_err().code,
        "source.redirects"
    );
    let headers = vec![
        ("cOoKiE".to_owned(), "session".to_owned()),
        ("authorization".to_owned(), "Bearer token".to_owned()),
        ("PROXY-AUTHORIZATION".to_owned(), "Basic token".to_owned()),
        ("Accept".to_owned(), "*/*".to_owned()),
    ];
    let (_, left) = next_hop(&from, "https://b.com", &headers, 0).unwrap();
    assert_eq!(left, [("Accept".to_owned(), "*/*".to_owned())]);
    let (_, changed_port) = next_hop(&from, "https://a.com:444", &headers, 0).unwrap();
    assert_eq!(changed_port.len(), 1);
    let (_, changed_scheme) = next_hop(&from, "http://a.com/x", &headers, 0).unwrap();
    assert_eq!(changed_scheme.len(), 1);
}
