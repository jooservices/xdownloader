//! Scans a page that builds its links with JavaScript.
//!
//! The scripts of the page run in a Chrome or Edge that the user has already installed, driven
//! over the Chrome DevTools Protocol, and hardened by these rules: every request of the browser
//! goes through a proxy of the engine that uses the Lane and net-kit; the profile is new for each
//! scan and deleted after it; downloads are denied; popups are closed; a watchdog stops a browser
//! that takes too much memory; the sandbox of the browser is never switched off. Only the DOM as
//! HTML text leaves this crate.
mod browser;
mod cdp;
mod launch;
mod page;
mod proxy;
mod watchdog;

use crate::cdp::{Cdp, Event};
use crate::launch::{Browser, Profile};
use crate::proxy::{Origin, Proxy};
use crate::watchdog::Verdict;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, sleep_until, timeout};
use url::Url;
use xd_core::control::Failure;
use xd_core::lane::Lane;
use xd_core::source::{Request, SourceError};
use xd_net_kit::{bad_link, proxy_of};
use xd_platform_os::{Processes, SystemProcesses};

/// The quiet time: the page is settled when it has loaded, nothing is in flight and nothing new
/// came for this long.
pub const SETTLE: Duration = Duration::from_millis(1000);
/// The time for the whole scan of one page, from the navigation.
pub const PAGE: Duration = Duration::from_secs(20);
/// The memory of the whole tree of the browser, in MiB.
pub const MEMORY_MIB: u64 = 1024;
/// The time the browser has to start; it is not part of [`PAGE`].
pub use crate::launch::START;

/// How long and how much a scan may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The whole scan of the page, from the navigation.
    pub page: Duration,
    /// The quiet time that settles the page.
    pub settle: Duration,
    /// The memory of the whole tree of the browser, in MiB (PSS on Linux, physical on Windows).
    pub memory_mib: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            page: PAGE,
            settle: SETTLE,
            memory_mib: MEMORY_MIB,
        }
    }
}

/// What the scan did not allow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blocked {
    /// The requests that the proxy refused, with their failure codes.
    pub requests: Vec<Failure>,
    /// The windows that the page opened; each was closed.
    pub popups: u32,
    /// The downloads that the page started; each was denied.
    pub downloads: u32,
}

/// A page after its scripts ran.
#[derive(Clone, Debug)]
pub struct Rendered {
    /// The address after the redirects.
    pub url: Url,
    /// The DOM as HTML text; every shadow root is the child content of its host.
    pub html: String,
    /// What the scan did not allow.
    pub blocked: Blocked,
}

/// Scans pages with the browser of the user, one page at a time.
pub struct Scanner {
    browser: PathBuf,
    limits: Limits,
    work_dir: Option<PathBuf>,
    turn: Arc<Semaphore>,
    processes: Arc<dyn Processes>,
}

impl std::fmt::Debug for Scanner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scanner")
            .field("browser", &self.browser)
            .field("limits", &self.limits)
            .field("work_dir", &self.work_dir)
            .finish_non_exhaustive()
    }
}

pub(crate) fn failure(code: &str) -> SourceError {
    SourceError::Permanent(Failure::new(code))
}

/// The browser ended or broke, or said something that is not taken.
pub(crate) fn crashed() -> SourceError {
    failure("crawl.js_crashed")
}

impl Scanner {
    /// Finds the browser: `browser_path` when it is set, else the first Chrome or Edge of the system.
    ///
    /// # Errors
    /// `crawl.browser_missing`: none found, or `browser_path` is not an executable file.
    pub fn find(browser_path: Option<&Path>) -> Result<Self, SourceError> {
        Self::find_in(browser_path, &browser::Places::of_this_computer())
    }

    fn find_in(browser_path: Option<&Path>, places: &browser::Places) -> Result<Self, SourceError> {
        let browser = browser::locate(browser_path, places)
            .ok_or_else(|| failure("crawl.browser_missing"))?;
        Ok(Self {
            browser,
            limits: Limits::default(),
            work_dir: None,
            turn: Arc::new(Semaphore::new(1)),
            processes: Arc::new(SystemProcesses),
        })
    }

    /// Other limits, for a test that needs a shorter time or a lower memory.
    #[must_use]
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Where the profile folders are made; the default is the temporary folder of the system.
    #[must_use]
    pub fn with_work_dir(mut self, dir: PathBuf) -> Self {
        self.work_dir = Some(dir);
        self
    }

    /// Opens `request.link` in the browser and returns the page after its scripts ran. The headers,
    /// the cookies and the credential of the request are not given to the browser.
    ///
    /// # Errors
    /// `crawl.js_timeout`, `crawl.js_memory_limit`, `crawl.js_crashed`, `crawl.sandbox_unavailable`,
    /// `crawl.browser_missing`, `crawl.unreachable`, `source.redirects`, `source.refused` (with
    /// `status`) and `network.private_address`.
    pub async fn scan(
        &self,
        request: &Request,
        lane: Arc<dyn Lane>,
    ) -> Result<Rendered, SourceError> {
        let link = Url::parse(&request.link)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
            .ok_or_else(bad_link)?;
        let asked = Origin::of(&link).ok_or_else(bad_link)?;
        let user_proxy = proxy_of(request).map_err(SourceError::Permanent)?;
        // One scan at a time: the next waits until the tree of this one is gone.
        let _turn = self.turn.acquire().await.map_err(|_| crashed())?;
        let base = self.work_dir.clone().unwrap_or_else(std::env::temp_dir);
        let profile = Profile::create(&base).map_err(|_| crashed())?;
        let proxy = Proxy::start(lane, asked, user_proxy)
            .await
            .map_err(|_| crashed())?;
        let browser = Browser::start(
            &self.browser,
            profile.path(),
            proxy.port(),
            Arc::clone(&self.processes),
        )
        .await?;
        self.run(browser, &proxy, &link).await
    }

    /// Reads the page and ends the browser, whatever came out.
    async fn run(
        &self,
        mut browser: Browser,
        proxy: &Proxy,
        link: &Url,
    ) -> Result<Rendered, SourceError> {
        let result = self.read(&mut browser, proxy, link).await;
        browser.end().await;
        let read = result?;
        Ok(Rendered {
            url: read.url,
            html: read.html,
            blocked: Blocked {
                requests: proxy
                    .refusals()
                    .into_iter()
                    .map(|refusal| refusal.failure.with("host", refusal.host))
                    .collect(),
                popups: read.popups,
                downloads: read.downloads,
            },
        })
    }

    async fn read(
        &self,
        browser: &mut Browser,
        proxy: &Proxy,
        link: &Url,
    ) -> Result<page::Read, SourceError> {
        let (cdp, mut events, tab) = open_page(browser.socket()).await?;
        let limits = self.limits;
        let pid = browser.pid();
        let over = async {
            match watchdog::watch(Arc::clone(&self.processes), pid, limits.memory_mib).await {
                Verdict::Over(_) => {}
                Verdict::Gone => std::future::pending().await,
            }
        };
        let reading = page::read(&cdp, &mut events, &tab, link, limits.settle, proxy);
        // The memory comes first: when it and the time fire together, the memory failure wins.
        let outcome = tokio::select! {
            biased;
            () = over => Err(failure("crawl.js_memory_limit").with_value("limit_mib", limits.memory_mib)),
            read = reading => read,
            () = sleep_until(Instant::now() + limits.page) => Err(failure("crawl.js_timeout").with_value("seconds", limits.page.as_secs())),
            () = browser.exited() => Err(crashed()),
        };
        if outcome.is_ok() {
            // The page is read: close the browser the polite way; the tree is killed after it.
            let _ = timeout(
                Duration::from_secs(2),
                cdp.call(None, "Browser.close", serde_json::json!({})),
            )
            .await;
        }
        outcome
    }
}

/// Connects to the socket of the browser and makes the page, within the time to start.
async fn open_page(
    socket: &str,
) -> Result<(Cdp, UnboundedReceiver<Event>, page::Tab), SourceError> {
    let (cdp, events) = timeout(START, Cdp::connect(socket))
        .await
        .map_err(|_| crashed())?
        .map_err(|_| crashed())?;
    let tab = timeout(START, page::prepare(&cdp))
        .await
        .map_err(|_| crashed())?
        .map_err(|_| crashed())?;
    Ok((cdp, events, tab))
}

/// A coded failure that carries a value, as the catalogue words it.
trait WithValue {
    fn with_value(self, key: &str, value: impl ToString) -> Self;
}

impl WithValue for SourceError {
    fn with_value(self, key: &str, value: impl ToString) -> Self {
        match self {
            Self::Permanent(failure) => Self::Permanent(failure.with(key, value)),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_limits_are_those_of_the_design() {
        let limits = Limits::default();
        assert_eq!(limits.page, Duration::from_secs(20));
        assert_eq!(limits.settle, Duration::from_secs(1));
        assert_eq!(limits.memory_mib, 1024);
        assert_eq!(START, Duration::from_secs(10));
    }

    #[test]
    fn no_browser_is_crawl_browser_missing() {
        let error = Scanner::find_in(None, &browser::Places::default())
            .err()
            .unwrap();
        assert!(matches!(error, SourceError::Permanent(f) if f.code == "crawl.browser_missing"));
    }

    #[test]
    fn a_value_is_added_to_a_permanent_failure_only() {
        let coded = failure("crawl.js_timeout").with_value("seconds", 20);
        assert!(matches!(coded, SourceError::Permanent(f) if f.values["seconds"] == "20"));
        assert!(matches!(
            SourceError::Changed.with_value("a", 1),
            SourceError::Changed
        ));
    }
}
