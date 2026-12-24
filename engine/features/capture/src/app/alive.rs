//! Is a link alive? Asked without loading the file.
use std::collections::HashMap;
use std::sync::Arc;

use futures_util::future::join_all;
use tokio::sync::Semaphore;
use xd_core::lane::Lane;
use xd_core::source::{Fit, Probe, Request, Source, SourceError};

/// Links asked at the same time.
const AT_ONCE: usize = 8;
/// Links asked at the same time on one site.
const PER_SITE: usize = 2;

/// What a check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Alive {
    /// The server has it.
    Yes {
        /// Size of the file, when the server tells it.
        size: Option<u64>,
    },
    /// The server does not have it.
    No {
        /// Why, for example `source.missing`.
        code: String,
    },
    /// The check did not decide: a busy server, a sign-in, or no source that fits.
    Unknown,
}

/// The size of everything behind the link; `None` when one part does not tell it.
fn total(probe: &Probe) -> Option<u64> {
    if probe.items.is_empty() {
        return None;
    }
    probe
        .items
        .iter()
        .try_fold(0_u64, |sum, item| sum.checked_add(item.size?))
}

/// Asks the source, which loads at most one byte, whether the link is alive.
pub async fn check(source: &dyn Source, request: &Request, lane: &dyn Lane) -> Alive {
    match source.probe(request, lane).await {
        Ok(probe) => Alive::Yes {
            size: total(&probe),
        },
        Err(SourceError::Permanent(failure)) => Alive::No { code: failure.code },
        Err(SourceError::Transient { .. } | SourceError::AuthRequired | SourceError::Changed) => {
            Alive::Unknown
        }
    }
}

/// Checks many links with the sources that exist.
pub struct Checker {
    sources: Vec<Arc<dyn Source>>,
    lane: Arc<dyn Lane>,
}

impl Checker {
    /// A checker that asks over `lane`.
    pub fn new(sources: Vec<Arc<dyn Source>>, lane: Arc<dyn Lane>) -> Self {
        Self { sources, lane }
    }

    /// The source that fits best; equal fits are decided by the id, never by the order.
    fn best(&self, request: &Request) -> Option<&dyn Source> {
        self.sources
            .iter()
            .map(|source| (source.fit(request), source))
            .filter(|(fit, _)| *fit != Fit::No)
            .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.id().cmp(a.1.id())))
            .map(|(_, source)| source.as_ref())
    }

    async fn one(&self, request: &Request) -> Alive {
        match self.best(request) {
            Some(source) => check(source, request, self.lane.as_ref()).await,
            None => Alive::Unknown,
        }
    }

    /// The answers in the order of the requests: 8 at a time and 2 on one site.
    pub async fn check_all(&self, requests: &[Request]) -> Vec<Alive> {
        let all = Semaphore::new(AT_ONCE);
        let mut sites: HashMap<&str, Semaphore> = HashMap::new();
        for request in requests {
            sites
                .entry(request.site())
                .or_insert_with(|| Semaphore::new(PER_SITE));
        }
        join_all(requests.iter().map(|request| async {
            // The site first: a request that waits for its site must not hold one of the 8 places.
            let _site = sites[request.site()].acquire().await;
            let _place = all.acquire().await;
            self.one(request).await
        }))
        .await
    }
}
