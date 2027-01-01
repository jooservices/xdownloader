//! The scans with a real browser. Every hardening rule has a test here that fails when the rule
//! is taken away: the proxy (loopback, local network, redirects), the new profile, the denied
//! downloads, the closed popups, the memory watchdog and the time limit.
use crate::helpers::{
    MemoryWatch, RecordingLane, assert_clean, failed, files_below, left_in, limits, links, request,
    scanner, work_folder,
};
use crate::site::Site;
use std::sync::Arc;
use std::time::{Duration, Instant};
use xd_core::lane::Lane;
use xd_feature_grabber::{Limits, Rendered};

/// What a scan gave, the folder it worked in and the time the scan itself took.
type Done = (
    Result<Rendered, xd_core::source::SourceError>,
    tempfile::TempDir,
    Duration,
);

async fn scan_with(site: &Site, path: &str, limits: Option<Limits>, lane: Arc<dyn Lane>) -> Done {
    let work = work_folder();
    let mut scanner = scanner(&work);
    if let Some(limits) = limits {
        scanner = scanner.with_limits(limits);
    }
    let start = Instant::now();
    let result = scanner.scan(&request(&site.url(path)), lane).await;
    let took = start.elapsed();
    assert_clean(&work);
    (result, work, took)
}

async fn scan(site: &Site, path: &str) -> Rendered {
    let lane = Arc::new(RecordingLane::default());
    scan_with(site, path, None, lane).await.0.unwrap()
}

fn files(site: &Site, names: &[&str], folder: &str) -> Vec<String> {
    names
        .iter()
        .map(|name| site.url(&format!("{folder}/{name}.zip")))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pages_built_by_script_give_their_links_once_in_order_within_the_limit() {
    let site = Site::start().await;
    let cases: [(&str, &[&str], &str); 7] = [
        ("/static", &["a", "b", "c"], "/files"),
        ("/js/timer", &["a", "b", "c"], "/files"),
        ("/js/fetch", &["a", "b", "c"], "/files"),
        ("/js/shadow-open", &["a", "b", "c"], "/files"),
        ("/js/shadow-closed", &["a", "b"], "/files"),
        ("/js/base", &["a", "b", "c"], "/mirror"),
        ("/js/module", &["a", "b", "c"], "/files"),
    ];
    for (path, names, folder) in cases {
        let start = Instant::now();
        let rendered = scan(&site, path).await;
        assert_eq!(links(&rendered), files(&site, names, folder), "{path}");
        assert!(start.elapsed() < Duration::from_secs(20), "{path}");
        assert_eq!(rendered.url.as_str(), site.url(path), "{path}");
        assert!(rendered.blocked.requests.is_empty(), "{path}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_redirect_of_the_page_gives_the_final_address_as_the_base_of_the_links() {
    let site = Site::start().await;
    let rendered = scan(&site, "/js/start").await;
    assert_eq!(rendered.url.as_str(), site.url("/js/timer"));
    assert_eq!(links(&rendered), files(&site, &["a", "b", "c"], "/files"));
}

/// Scans `/js/loop` with `limits` until one scan ends within `bounds`. Every scan must end with
/// `crawl.js_timeout` with the seconds of the limit and must not be shorter than the limit. A scan
/// that is longer than the bound is tried again (up to three times): on a busy computer the start
/// of the browser alone can take seconds, and a scan that is never inside the bound fails the test.
async fn loop_ends_within(
    site: &Site,
    limits: Option<Limits>,
    seconds: u64,
    upper: u64,
) -> Duration {
    let mut took = Vec::new();
    for _ in 0..3 {
        let lane = Arc::new(RecordingLane::default());
        let (result, _work, spent) = scan_with(site, "/js/loop", limits, lane).await;
        let (code, values) = failed(result);
        assert_eq!(code, "crawl.js_timeout");
        assert_eq!(values, [("seconds".to_owned(), seconds.to_string())]);
        assert!(spent >= Duration::from_secs(seconds), "{spent:?}");
        eprintln!("the scan of /js/loop with the limit {seconds} s took {spent:?}");
        if spent <= Duration::from_secs(upper) {
            return spent;
        }
        took.push(spent);
    }
    panic!("no scan ended within {upper} s: {took:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_never_ends_is_closed_and_named_after_the_limit_and_the_next_scan_works() {
    let site = Site::start().await;
    loop_ends_within(&site, None, 20, 25).await;
    let rendered = scan(&site, "/js/timer").await;
    assert_eq!(links(&rendered).len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shorter_limit_gives_the_failure_in_its_own_time() {
    let site = Site::start().await;
    loop_ends_within(&site, Some(limits(3, 1024)), 3, 6).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_failures_of_the_page_are_named() {
    let site = Site::start().await;
    let lane = || Arc::new(RecordingLane::default());
    let (loops, _, _) = scan_with(&site, "/js/redirect-loop", None, lane()).await;
    assert_eq!(failed(loops).0, "source.redirects");
    let (missing, _, _) = scan_with(&site, "/nothing-here", None, lane()).await;
    assert_eq!(
        failed(missing),
        (
            "source.refused".to_owned(),
            vec![("status".to_owned(), "404".to_owned())]
        )
    );
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let work = work_folder();
    let result = scanner(&work)
        .scan(&request(&format!("http://127.0.0.1:{closed}/")), lane())
        .await;
    assert_eq!(failed(result).0, "crawl.unreachable");
    assert_clean(&work);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bad_page_reaches_nothing_of_the_computer_of_the_user() {
    let site = Site::start().await;
    let lane = Arc::new(RecordingLane::default());
    let work = work_folder();
    let folder = work.path().to_path_buf();
    let watcher = tokio::spawn(async move {
        let mut seen = Vec::new();
        loop {
            seen.extend(files_below(&folder).into_iter().filter(|path| {
                let name = path.to_string_lossy();
                name.ends_with(".bin") || name.ends_with(".crdownload")
            }));
            tokio::time::sleep(Duration::from_millis(20)).await;
            if !seen.is_empty() {
                return seen;
            }
        }
    });
    let scanner = scanner(&work);
    let rendered = scanner
        .scan(&request(&site.url("/js/evil")), lane.clone())
        .await
        .unwrap();
    assert!(
        !watcher.is_finished(),
        "a download wrote a file: {:?}",
        watcher.await
    );
    watcher.abort();
    assert_clean(&work);

    // Nothing reached the canary, and the lane never connected to an address of the user.
    assert_eq!(site.canary.seen(), 0);
    assert!(!lane.reached_port("127.0.0.1", site.canary.port));
    assert!(!lane.reached("192.168.254.254"));
    assert!(!lane.reached("169.254.169.254"));
    assert!(
        lane.reached_port("127.0.0.1", site.port),
        "the site itself was asked for"
    );

    // Every request to them was refused for its address, and the page earned none of its links.
    let hosts: Vec<String> = rendered
        .blocked
        .requests
        .iter()
        .inspect(|failure| assert_eq!(failure.code, "network.private_address"))
        .map(|failure| failure.values["host"].clone())
        .collect();
    for host in ["127.0.0.1", "192.168.254.254", "169.254.169.254"] {
        assert!(hosts.iter().any(|seen| seen == host), "{host} in {hosts:?}");
    }
    let leaks: Vec<String> = links(&rendered)
        .into_iter()
        .filter(|link| link.contains("/leak/"))
        .collect();
    assert!(leaks.is_empty(), "{leaks:?}");

    // The downloads were denied and counted, the popup was closed and counted.
    assert_eq!(rendered.blocked.downloads, 2);
    assert_eq!(rendered.blocked.popups, 1);
    let downloaded = std::env::var_os("HOME")
        .map(|home| std::path::PathBuf::from(home).join("Downloads/evil.bin"));
    assert!(downloaded.is_none_or(|path| !path.exists()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_asked_origin_may_be_on_loopback_and_other_ports_of_it_are_refused() {
    let site = Site::start().await;
    let fetched = scan(&site, "/js/fetch").await;
    assert_eq!(links(&fetched).len(), 3);
    // The same host on another port is another origin: a redirect to it is refused.
    let lane = Arc::new(RecordingLane::default());
    let (other_port, _, _) = scan_with(&site, "/js/to-canary", None, lane.clone()).await;
    assert_eq!(failed(other_port).0, "network.private_address");
    assert_eq!(site.canary.seen(), 0);
    assert!(!lane.reached_port("127.0.0.1", site.canary.port));
    // A redirect to the local network is refused before any connection is made.
    let (to_lan, _, _) = scan_with(&site, "/js/to-lan", None, lane.clone()).await;
    assert_eq!(failed(to_lan).0, "network.private_address");
    assert!(!lane.reached("192.168.254.254"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_of_a_page_reaches_the_next_scan_and_the_folder_is_empty_after_each() {
    let site = Site::start().await;
    let expected = vec![site.url("/seen/||")];
    for _ in 0..2 {
        let rendered = scan(&site, "/js/state").await;
        assert_eq!(links(&rendered), expected);
    }
    let lane = Arc::new(RecordingLane::default());
    let (failure, work, _) = scan_with(&site, "/js/loop", Some(limits(2, 1024)), lane).await;
    assert_eq!(failed(failure).0, "crawl.js_timeout");
    assert!(files_below(work.path()).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_takes_more_memory_than_the_limit_is_stopped_with_its_whole_tree() {
    let site = Site::start().await;
    let start = Instant::now();
    let lane = Arc::new(RecordingLane::default());
    let work = work_folder();
    let memory = MemoryWatch::start(work.path());
    let result = scanner(&work)
        .with_limits(limits(20, 256))
        .scan(&request(&site.url("/js/hog")), lane)
        .await;
    let peak = memory.stop();
    let (code, values) = failed(result);
    assert_eq!(code, "crawl.js_memory_limit");
    assert_eq!(values, [("limit_mib".to_owned(), "256".to_owned())]);
    assert!(
        start.elapsed() <= Duration::from_secs(15),
        "{:?}",
        start.elapsed()
    );
    assert_clean(&work);
    eprintln!("PSS of the tree of /js/hog with the limit 256 MiB: {peak} MiB at most");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_normal_page_finishes_under_the_default_memory_limit() {
    let site = Site::start().await;
    let work = work_folder();
    let memory = MemoryWatch::start(work.path());
    let lane = Arc::new(RecordingLane::default());
    let rendered = scanner(&work)
        .with_limits(limits(20, 1024))
        .scan(&request(&site.url("/static")), lane)
        .await
        .unwrap();
    let peak = memory.stop();
    assert_eq!(links(&rendered).len(), 3);
    assert_clean(&work);
    eprintln!("PSS of the tree of /static with the limit 1024 MiB: {peak} MiB at most");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_scans_started_together_run_one_after_the_other() {
    let site = Site::start().await;
    let work = work_folder();
    let scanner = Arc::new(scanner(&work));
    let lane: Arc<dyn Lane> = Arc::new(RecordingLane::default());
    let folder = work.path().to_path_buf();
    let sampler = tokio::spawn(async move {
        let mut most = 0;
        loop {
            let folders: std::collections::BTreeSet<String> = xd_platform_os::processes()
                .into_iter()
                .filter(|process| process.command.contains(folder.to_string_lossy().as_ref()))
                .filter_map(|process| {
                    let at = process.command.find("xd-grabber-")?;
                    Some(process.command[at..].chars().take(27).collect())
                })
                .collect();
            most = most.max(folders.len());
            if most > 1 {
                return most;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    });
    let link = request(&site.url("/js/timer"));
    let (first, second) = tokio::join!(
        scanner.scan(&link, lane.clone()),
        scanner.scan(&link, lane.clone())
    );
    assert_eq!(links(&first.unwrap()).len(), 3);
    assert_eq!(links(&second.unwrap()).len(), 3);
    assert!(!sampler.is_finished(), "two browsers ran at the same time");
    sampler.abort();
    assert_clean(&work);
    assert!(left_in(work.path()).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn headers_cookies_and_credentials_of_the_request_are_not_given_to_the_browser() {
    let site = Site::start().await;
    let work = work_folder();
    let mut asked = request(&site.url("/js/state"));
    asked
        .headers
        .push(("Cookie".to_owned(), "secret=1".to_owned()));
    asked.credential = Some("saved".to_owned());
    let lane = Arc::new(RecordingLane::default());
    let rendered = scanner(&work).scan(&asked, lane).await.unwrap();
    assert_eq!(links(&rendered), vec![site.url("/seen/||")]);
    assert_clean(&work);
}
