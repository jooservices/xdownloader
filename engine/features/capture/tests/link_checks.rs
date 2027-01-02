//! Are many links alive, without loading the files?
mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use common::{NoLoad, TcpLane, WireSource, item};
use xd_core::control::Failure;
use xd_core::lane::Lane;
use xd_core::source::{Fit, Probe, Request, Source, SourceError, Transfer};
use xd_feature_capture::app::alive::{Alive, Checker, check};
use xd_test_kit::{Act, FakeServer};

fn request(link: &str) -> Request {
    Request {
        link: link.into(),
        ..Request::default()
    }
}

fn wire_checker(source: WireSource) -> Checker {
    Checker::new(vec![Arc::new(source)], Arc::new(TcpLane::default()))
}

#[tokio::test]
async fn ac1_100_links_of_which_10_are_missing_load_no_file() {
    let server = FakeServer::start(7).await;
    for n in 0..90 {
        server.file(&format!("/f{n}"), 1_000);
    }
    let source = WireSource::new();
    let received = Arc::clone(&source.received);
    let requests: Vec<Request> = (0..100)
        .map(|n| request(&format!("{}/f{n}", server.url)))
        .collect();
    let answers = wire_checker(source).check_all(&requests).await;
    assert_eq!(answers.len(), 100);
    for (n, answer) in answers.iter().enumerate() {
        if n < 90 {
            assert_eq!(answer, &Alive::Yes { size: Some(1_000) }, "link {n}");
        } else {
            let code = "source.missing".to_string();
            assert_eq!(answer, &Alive::No { code }, "link {n}");
        }
    }
    assert!(received.load(Ordering::SeqCst) < 100_000);
}

#[tokio::test]
async fn ac2_a_server_that_refuses_head_is_asked_for_one_byte() {
    let server = FakeServer::start(7).await;
    server.file("/a", 1234);
    server.script("/a", vec![Act::Status(405), Act::Serve]);
    let answer = check(
        &WireSource::new(),
        &request(&format!("{}/a", server.url)),
        &TcpLane::default(),
    )
    .await;
    assert_eq!(answer, Alive::Yes { size: Some(1234) });
    let seen = server.requests.lock().unwrap().clone();
    let asked: Vec<_> = seen
        .iter()
        .map(|s| (s.method.as_str(), s.range.clone()))
        .collect();
    assert_eq!(asked, [("HEAD", None), ("GET", Some(0..1))]);
}

/// A source that answers what it is told and never touches the network.
struct Stub {
    id: &'static str,
    fit: Fit,
    answer: fn() -> Result<Probe, SourceError>,
}

#[async_trait]
impl Source for Stub {
    fn id(&self) -> &str {
        self.id
    }
    fn fit(&self, _req: &Request) -> Fit {
        self.fit
    }
    async fn probe(&self, _req: &Request, _lane: &dyn Lane) -> Result<Probe, SourceError> {
        (self.answer)()
    }
    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(&NoLoad)
    }
}

fn stub(answer: fn() -> Result<Probe, SourceError>) -> Stub {
    Stub {
        id: "stub",
        fit: Fit::Generic,
        answer,
    }
}

async fn answer_of(answer: fn() -> Result<Probe, SourceError>) -> Alive {
    check(
        &stub(answer),
        &request("https://a.test/x"),
        &TcpLane::default(),
    )
    .await
}

fn files(sizes: &[Option<u64>]) -> Result<Probe, SourceError> {
    Ok(Probe {
        items: sizes.iter().map(|s| item(*s)).collect(),
        resumable: false,
    })
}

#[tokio::test]
async fn one_file_gives_its_size() {
    assert_eq!(
        answer_of(|| files(&[Some(9)])).await,
        Alive::Yes { size: Some(9) }
    );
}

#[tokio::test]
async fn many_files_give_the_sum_of_their_sizes() {
    assert_eq!(
        answer_of(|| files(&[Some(9), Some(1)])).await,
        Alive::Yes { size: Some(10) }
    );
}

#[tokio::test]
async fn a_file_of_unknown_size_makes_the_size_unknown() {
    assert_eq!(
        answer_of(|| files(&[Some(9), None])).await,
        Alive::Yes { size: None }
    );
}

#[tokio::test]
async fn a_sum_that_does_not_fit_makes_the_size_unknown() {
    assert_eq!(
        answer_of(|| files(&[Some(u64::MAX), Some(1)])).await,
        Alive::Yes { size: None }
    );
}

#[tokio::test]
async fn no_file_is_alive_with_unknown_size() {
    assert_eq!(answer_of(|| files(&[])).await, Alive::Yes { size: None });
}

#[tokio::test]
async fn a_permanent_failure_says_no_with_its_code() {
    let answer = answer_of(|| Err(SourceError::Permanent(Failure::new("source.missing")))).await;
    assert_eq!(
        answer,
        Alive::No {
            code: "source.missing".into()
        }
    );
}

#[tokio::test]
async fn a_site_that_wants_a_sign_in_is_not_known() {
    assert_eq!(
        answer_of(|| Err(SourceError::AuthRequired)).await,
        Alive::Unknown
    );
}

#[tokio::test]
async fn a_changed_file_is_not_known() {
    assert_eq!(
        answer_of(|| Err(SourceError::Changed)).await,
        Alive::Unknown
    );
}

#[tokio::test]
async fn a_failure_worth_another_try_is_not_known() {
    let answer = answer_of(|| {
        Err(SourceError::Transient {
            reason: xd_core::source::TransientReason::Interrupted,
            retry_after_secs: Some(3),
        })
    })
    .await;
    assert_eq!(answer, Alive::Unknown);
}

fn checker_of(sources: Vec<Stub>) -> Checker {
    let sources: Vec<Arc<dyn Source>> = sources.into_iter().map(|s| Arc::new(s) as _).collect();
    Checker::new(sources, Arc::new(TcpLane::default()))
}

async fn one(checker: &Checker) -> Alive {
    checker
        .check_all(&[request("https://a.test/x")])
        .await
        .remove(0)
}

#[tokio::test]
async fn no_source_that_fits_means_not_known() {
    let no = Stub {
        fit: Fit::No,
        ..stub(|| files(&[Some(1)]))
    };
    assert_eq!(one(&checker_of(vec![no])).await, Alive::Unknown);
    assert_eq!(one(&checker_of(vec![])).await, Alive::Unknown);
}

#[tokio::test]
async fn the_best_fit_asks_whatever_the_order() {
    let generic = Stub {
        id: "a",
        ..stub(|| files(&[Some(1)]))
    };
    let exact = Stub {
        id: "b",
        fit: Fit::Exact,
        answer: || files(&[Some(2)]),
    };
    let expected = Alive::Yes { size: Some(2) };
    assert_eq!(one(&checker_of(vec![generic, exact])).await, expected);
}

#[tokio::test]
async fn equal_fits_are_decided_by_the_id() {
    let first = Stub {
        id: "a",
        ..stub(|| files(&[Some(1)]))
    };
    let second = Stub {
        id: "b",
        ..stub(|| files(&[Some(2)]))
    };
    let expected = Alive::Yes { size: Some(1) };
    assert_eq!(one(&checker_of(vec![second, first])).await, expected);
}

/// Counts how many probes run at once, in total and for each site.
#[derive(Default)]
struct Busy {
    now: AtomicUsize,
    most: AtomicUsize,
    sites: std::sync::Mutex<HashMap<String, (usize, usize)>>,
}

struct Slow(Arc<Busy>);

#[async_trait]
impl Source for Slow {
    fn id(&self) -> &str {
        "slow"
    }
    fn fit(&self, _req: &Request) -> Fit {
        Fit::Generic
    }
    async fn probe(&self, req: &Request, _lane: &dyn Lane) -> Result<Probe, SourceError> {
        let busy = &self.0;
        let now = busy.now.fetch_add(1, Ordering::SeqCst) + 1;
        busy.most.fetch_max(now, Ordering::SeqCst);
        let site = req.site().to_string();
        {
            let mut sites = busy.sites.lock().unwrap();
            let entry = sites.entry(site.clone()).or_default();
            entry.0 += 1;
            entry.1 = entry.1.max(entry.0);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        busy.sites.lock().unwrap().get_mut(&site).unwrap().0 -= 1;
        busy.now.fetch_sub(1, Ordering::SeqCst);
        Ok(Probe {
            items: vec![item(Some(req.link.len() as u64))],
            resumable: false,
        })
    }
    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(&NoLoad)
    }
}

#[tokio::test(start_paused = true)]
async fn eight_at_a_time_and_two_for_each_site() {
    let busy = Arc::new(Busy::default());
    let checker = Checker::new(
        vec![Arc::new(Slow(Arc::clone(&busy)))],
        Arc::new(TcpLane::default()),
    );
    let requests: Vec<Request> = (0..40)
        .map(|n| request(&format!("https://site{}.test/{n}", n / 4)))
        .collect();
    let answers = checker.check_all(&requests).await;
    assert_eq!(busy.most.load(Ordering::SeqCst), 8);
    let per_site: Vec<usize> = busy.sites.lock().unwrap().values().map(|v| v.1).collect();
    assert_eq!(per_site.len(), 10);
    assert_eq!(per_site.iter().max(), Some(&2));
    for (answer, request) in answers.iter().zip(&requests) {
        let size = Some(request.link.len() as u64);
        assert_eq!(answer, &Alive::Yes { size });
    }
}

#[tokio::test(start_paused = true)]
async fn one_site_alone_is_two_at_a_time() {
    let busy = Arc::new(Busy::default());
    let checker = Checker::new(
        vec![Arc::new(Slow(Arc::clone(&busy)))],
        Arc::new(TcpLane::default()),
    );
    let requests: Vec<Request> = (0..9)
        .map(|n| request(&format!("https://one.test/{n}")))
        .collect();
    checker.check_all(&requests).await;
    assert_eq!(busy.most.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn no_link_gives_no_answer() {
    assert!(checker_of(vec![]).check_all(&[]).await.is_empty());
}
