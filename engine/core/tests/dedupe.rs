//! AC1 and AC2 of XDWL-154: normalising links and finding duplicate downloads by normal form.

use async_trait::async_trait;
use std::sync::Arc;
use tokio::sync::broadcast;
use xd_core::control::{Desired, Event, Events, Failure, New, Plan, Snapshot, State, Stop, Target};
use xd_core::dedupe::{duplicate_of, normal};
use xd_core::files::OnExisting;
use xd_core::resume::Mark;
use xd_core::source::{Item, Probe, Request};
use xd_core::supervisor::{Keep, Report, Supervisor, Work, on_existing_of};

fn snapshot(id: &str, link: &str, state: State, added_at: i64) -> Snapshot {
    Snapshot {
        id: id.into(),
        name: "f.zip".into(),
        target: Target::default(),
        request: Request {
            link: link.into(),
            ..Request::default()
        },
        desired: Desired::Running,
        state,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Plan::default(),
        failure: None,
        added_at,
        revision: 1,
    }
}

struct MemoryKeep;

#[async_trait]
impl Keep for MemoryKeep {
    async fn save(
        &self,
        _download: &Snapshot,
        _mark: Option<&Mark>,
        _events: &[Event],
    ) -> Result<(), Failure> {
        Ok(())
    }
}

struct StubWork;

#[async_trait]
impl Work for StubWork {
    async fn probe(&self, _download: &Snapshot) -> Result<Probe, Failure> {
        Ok(Probe {
            items: vec![Item {
                name: "f.zip".into(),
                size: Some(4),
                validator: None,
                modified: None,
                content_type: None,
                digests: vec![],
                mirrors: vec![],
            }],
            resumable: true,
        })
    }

    async fn load(
        &self,
        _download: &Snapshot,
        _probe: Probe,
        _mark: Option<Mark>,
        _stop: Stop,
        _report: Report,
    ) {
    }

    async fn progress(&self, _download: &Snapshot) -> Option<(u64, Mark)> {
        None
    }

    async fn publish(&self, _download: &Snapshot) -> Result<(), Failure> {
        Ok(())
    }
}

fn supervisor() -> Supervisor {
    let (tx, _rx) = broadcast::channel(16);
    Supervisor::by_caller(Arc::new(MemoryKeep), Arc::new(StubWork), Events(tx))
}

#[test]
fn duplicate_link_returns_existing_download_id_ac1() {
    let existing = vec![snapshot(
        "dl_1",
        "https://a.com/f.zip",
        State::Completed,
        1_000,
    )];

    assert_eq!(
        duplicate_of("HTTPS://A.com:443/f.zip#x", &existing).as_deref(),
        Some("dl_1")
    );
    assert_eq!(
        normal("HTTPS://A.com:443/f.zip#x"),
        normal("https://a.com/f.zip")
    );
}

#[test]
fn links_differing_only_in_query_value_are_not_duplicates_ac2() {
    let existing = vec![snapshot(
        "dl_1",
        "https://a.com/f?id=1",
        State::Completed,
        1_000,
    )];

    assert_eq!(duplicate_of("https://a.com/f?id=2", &existing), None);
    assert_eq!(
        duplicate_of("HTTPS://A.com:443/f?id=1#part", &existing).as_deref(),
        Some("dl_1")
    );
}

#[tokio::test]
async fn supervisor_duplicate_of_recognises_normalised_link_ac1() {
    let sup = supervisor();
    sup.adopt(
        snapshot("dl_1", "https://a.com/f.zip", State::Completed, 1_000),
        None,
    )
    .await;

    assert_eq!(
        sup.duplicate_of("HTTPS://A.com:443/f.zip#x")
            .await
            .as_deref(),
        Some("dl_1")
    );

    // Reusing Supervisor::again keeps the single duplicate rule (on_duplicate=replace)
    // and the newer redownload becomes the canonical duplicate match.
    let fresh = sup.again("dl_1").await.unwrap();
    let fresh_snap = sup.snapshot(&fresh).await.unwrap();
    assert_eq!(on_existing_of(&fresh_snap.request), OnExisting::Replace);
    assert_eq!(
        sup.duplicate_of("https://a.com/f.zip").await.as_deref(),
        Some(fresh.as_str())
    );

    // Removing both entries clears the duplicate match.
    sup.forget("dl_1").await;
    sup.forget(&fresh).await;
    assert_eq!(sup.duplicate_of("https://a.com/f.zip").await, None);
}

#[tokio::test]
async fn supervisor_duplicate_of_keeps_different_query_values_separate_ac2() {
    let sup = supervisor();
    let added = sup
        .add(New {
            request: Request {
                link: "https://a.com/f?id=1".into(),
                ..Request::default()
            },
            desired: Desired::Paused,
            owner: "local".into(),
            by: "user".into(),
            ..New::default()
        })
        .await
        .unwrap();

    assert_eq!(sup.duplicate_of("https://a.com/f?id=2").await, None);
    assert_eq!(
        sup.duplicate_of("HTTPS://A.com:443/f?id=1#top")
            .await
            .as_deref(),
        Some(added.as_str())
    );
}

#[test]
fn test_normal_handles_schemes_hosts_ports_fragments_and_queries() {
    let cases = [
        // Lower-case scheme and host; default port and fragment removed.
        ("HTTPS://A.COM:443/f.zip#section", "https://a.com/f.zip"),
        ("HTTP://Example.Org:80/a/b#x", "http://example.org/a/b"),
        (
            "FTP://Files.Example:21/pub/a.tar",
            "ftp://files.example/pub/a.tar",
        ),
        ("SFTP://Host.Example:22/dir/f", "sftp://host.example/dir/f"),
        ("WS://Socket.Example:80/feed#1", "ws://socket.example/feed"),
        ("WSS://Socket.Example:443/feed", "wss://socket.example/feed"),
        // Leading-zero default port and empty port are removed; non-default ports stay.
        ("https://A.com:0443/f.zip", "https://a.com/f.zip"),
        ("https://A.com:/f.zip", "https://a.com/f.zip"),
        ("https://A.com:8443/f.zip#x", "https://a.com:8443/f.zip"),
        ("http://A.com:443/f.zip", "http://a.com:443/f.zip"),
        ("https://A.com:80/f.zip", "https://a.com:80/f.zip"),
        ("custom://A.com:443/f.zip", "custom://a.com:443/f.zip"),
        ("https://A.com:99999/f.zip", "https://a.com:99999/f.zip"),
        // Path case, userinfo case, and query stay as they are.
        (
            "HTTPS://User:Secret@A.COM:443/Dir/File.ZIP?Key=Val&b=2#frag",
            "https://User:Secret@a.com/Dir/File.ZIP?Key=Val&b=2",
        ),
        ("HTTPS://A.com:443?id=1#frag", "https://a.com?id=1"),
        ("HTTPS://A.com:443", "https://a.com"),
        // IPv6 literals, non-standard authorities, and unicode hosts.
        (
            "HTTPS://[2001:DB8::1]:443/f.zip#x",
            "https://[2001:db8::1]/f.zip",
        ),
        (
            "https://[2001:DB8::1]:8443/f.zip",
            "https://[2001:db8::1]:8443/f.zip",
        ),
        ("https://[::1]/f.zip", "https://[::1]/f.zip"),
        ("https://[::1]extra/f.zip", "https://[::1]extra/f.zip"),
        ("https://[unclosed/f.zip", "https://[unclosed/f.zip"),
        ("https://A.com:bad/f.zip", "https://a.com:bad/f.zip"),
        ("https://MÜNCHEN.DE:443/f", "https://münchen.de/f"),
        // Non-authority schemes (e.g., magnet) and scheme-less inputs.
        ("MAGNET:?xt=urn:btih:ABC#tracker", "magnet:?xt=urn:btih:ABC"),
        ("H+T-T.P2://A.com/x", "h+t-t.p2://a.com/x"),
        ("://NoScheme/a#b", "://NoScheme/a"),
        ("1bad://A.com/a", "1bad://A.com/a"),
        ("a_b://A.com/a", "a_b://A.com/a"),
        ("/relative/Path?x=1#y", "/relative/Path?x=1"),
        ("#only-fragment", ""),
        ("", ""),
    ];
    for (input, expected) in cases {
        assert_eq!(normal(input), expected, "{input}");
    }
}

#[test]
fn test_duplicate_of_picks_newest_and_ignores_empty_links() {
    let items = vec![
        snapshot("dl_old", "https://a.com/f.zip", State::Completed, 100),
        snapshot("dl_mid_a", "https://a.com/f.zip#one", State::Paused, 200),
        snapshot("dl_mid_b", "HTTPS://A.com:443/f.zip", State::Failed, 200),
        snapshot("dl_other", "https://b.com/f.zip", State::Running, 300),
        snapshot("dl_empty", "", State::Queued, 400),
    ];

    assert_eq!(
        duplicate_of("https://a.com/f.zip", &items).as_deref(),
        Some("dl_mid_b")
    );
    assert_eq!(
        duplicate_of("https://b.com/f.zip", &items).as_deref(),
        Some("dl_other")
    );
    assert_eq!(duplicate_of("https://c.com/f.zip", &items), None);
    assert_eq!(duplicate_of("", &items), None);
    assert_eq!(duplicate_of("#frag", &items), None);
}

#[test]
fn test_duplicate_of_matches_every_download_state() {
    for state in [
        State::Held,
        State::Queued,
        State::Running,
        State::Paused,
        State::Completed,
        State::Failed,
    ] {
        let items = vec![snapshot("dl_s", "https://a.com/f.zip", state, 1)];
        assert_eq!(
            duplicate_of("HTTPS://A.com:443/f.zip#x", &items).as_deref(),
            Some("dl_s"),
            "state {state:?}"
        );
    }
}
