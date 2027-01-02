//! What every test needs: a scanner, a recording lane, the links of a page, and the check that a
//! scan left nothing behind.
use async_trait::async_trait;
#[cfg(not(target_os = "macos"))]
use scraper::{Html, Selector};
use std::net::IpAddr;
use std::path::Path;
#[cfg(not(target_os = "macos"))]
use std::path::PathBuf;
#[cfg(not(target_os = "macos"))]
use std::sync::Arc;
use std::sync::Mutex;
#[cfg(not(target_os = "macos"))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tokio::net::TcpStream;
#[cfg(not(target_os = "macos"))]
use url::Url;
use xd_core::lane::{Endpoint, Lane, LaneError, Stream};
use xd_core::source::{Request, SourceError};
#[cfg(not(target_os = "macos"))]
use xd_feature_grabber::{Limits, Rendered, Scanner};

/// A lane that connects like the normal one and writes down every connection it opens.
#[derive(Default)]
pub struct RecordingLane {
    pub connects: Mutex<Vec<Endpoint>>,
}

#[async_trait]
impl Lane for RecordingLane {
    fn id(&self) -> &str {
        "recording"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        self.connects.lock().unwrap().push(to.clone());
        let stream = TcpStream::connect((to.host.as_str(), to.port))
            .await
            .map_err(|_| LaneError::Refused)?;
        Ok(Box::new(stream))
    }
}

#[cfg(not(target_os = "macos"))]
impl RecordingLane {
    pub fn reached(&self, host: &str) -> bool {
        self.connects
            .lock()
            .unwrap()
            .iter()
            .any(|to| to.host == host)
    }

    pub fn reached_port(&self, host: &str, port: u16) -> bool {
        self.connects
            .lock()
            .unwrap()
            .iter()
            .any(|to| to.host == host && to.port == port)
    }
}

#[cfg(not(target_os = "macos"))]
/// The scanner of the tests: the browser of the computer, in a work folder of its own.
pub fn scanner(work: &TempDir) -> Scanner {
    Scanner::find(None)
        .unwrap_or_else(|_| {
            panic!("a browser is needed: set XD_TEST_BROWSER or install Chrome or Edge")
        })
        .with_work_dir(work.path().to_path_buf())
}

pub fn work_folder() -> TempDir {
    tempfile::Builder::new()
        .prefix("xd-grabber-test-")
        .tempdir()
        .unwrap()
}

pub fn request(link: &str) -> Request {
    Request {
        link: link.to_owned(),
        ..Request::default()
    }
}

/// The code and values of a failure of a scan.
pub fn code(error: &SourceError) -> (String, Vec<(String, String)>) {
    match error {
        SourceError::Permanent(failure) => (
            failure.code.clone(),
            failure
                .values
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        ),
        other => panic!("not a coded failure: {other:?}"),
    }
}

#[cfg(not(target_os = "macos"))]
pub fn failed(result: Result<Rendered, SourceError>) -> (String, Vec<(String, String)>) {
    match result {
        Ok(_) => panic!("the scan should have failed"),
        Err(error) => code(&error),
    }
}

#[cfg(not(target_os = "macos"))]
/// The links of the page as a reader of HTML finds them: `a` with `href`, in page order, joined
/// with the base of the page after its scripts (the `base` tag when there is one).
pub fn links(rendered: &Rendered) -> Vec<String> {
    let document = Html::parse_document(&rendered.html);
    let base = document
        .select(&Selector::parse("base[href]").unwrap())
        .next()
        .and_then(|base| rendered.url.join(base.value().attr("href")?).ok())
        .unwrap_or_else(|| rendered.url.clone());
    document
        .select(&Selector::parse("a[href]").unwrap())
        .filter_map(|a| base.join(a.value().attr("href")?).ok())
        .map(Url::into)
        .collect()
}

/// The browser processes of the scans in `work`: those that have its folder in their command line.
pub fn left_in(work: &Path) -> Vec<u32> {
    let marker = work.to_string_lossy().into_owned();
    xd_platform_os::processes()
        .into_iter()
        .filter(|process| process.command.contains(&marker))
        .map(|process| process.pid)
        .collect()
}

/// After a scan, in any way it ended: no process of the browser, and the work folder is empty.
pub fn assert_clean(work: &TempDir) {
    let start = Instant::now();
    while !left_in(work.path()).is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "processes of the browser are left: {:?}",
            left_in(work.path())
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let names: Vec<_> = std::fs::read_dir(work.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(names.is_empty(), "the work folder is not empty: {names:?}");
}

#[cfg(not(target_os = "macos"))]
/// Every file below `dir`, for a test that watches the disk.
pub fn files_below(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found
}

#[cfg(not(target_os = "macos"))]
/// The root process of the browser of a scan in `work` (it has the port of the DevTools in its
/// command line and is no helper of the browser), if it runs.
pub fn browser_root(work: &Path) -> Option<u32> {
    let marker = work.to_string_lossy().into_owned();
    xd_platform_os::processes()
        .into_iter()
        .find(|process| {
            process.command.contains(&marker)
                && process.command.contains("--remote-debugging-port")
                && !process.command.contains("--type=")
        })
        .map(|process| process.pid)
}

#[cfg(not(target_os = "macos"))]
/// Watches the browser of a scan and remembers the most memory its tree used, in MiB.
pub struct MemoryWatch {
    peak: Arc<AtomicU64>,
    task: tokio::task::JoinHandle<()>,
}

#[cfg(not(target_os = "macos"))]
impl MemoryWatch {
    pub fn start(work: &Path) -> Self {
        let peak = Arc::new(AtomicU64::new(0));
        let (seen, folder) = (Arc::clone(&peak), work.to_path_buf());
        let task = tokio::spawn(async move {
            loop {
                let measured = tokio::task::spawn_blocking({
                    let folder = folder.clone();
                    move || browser_root(&folder).and_then(xd_platform_os::tree_memory_mib)
                })
                .await
                .unwrap();
                if let Some(mib) = measured {
                    seen.fetch_max(mib, Ordering::SeqCst);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        Self { peak, task }
    }

    pub fn stop(self) -> u64 {
        self.task.abort();
        self.peak.load(Ordering::SeqCst)
    }
}

#[cfg(not(target_os = "macos"))]
pub fn limits(page_secs: u64, memory_mib: u64) -> Limits {
    Limits {
        page: Duration::from_secs(page_secs),
        memory_mib,
        ..Limits::default()
    }
}
