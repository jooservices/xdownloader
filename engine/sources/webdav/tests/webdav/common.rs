use async_trait::async_trait;
use futures_util::stream;
use std::{net::IpAddr, ops::Range, sync::Mutex};
use tokio::net::TcpStream;
use xd_core::{
    lane::{Endpoint, Lane, LaneError, Stream},
    source::{
        Fit, Item, Managed, ManagedSource, Opened, Probe, RangedSource, Request, Source,
        SourceError, Transfer,
    },
};

/// A lane that opens a plain TCP connection to the endpoint it is given.
pub struct TcpLane;

#[async_trait]
impl Lane for TcpLane {
    fn id(&self) -> &str {
        "tcp"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        let stream = TcpStream::connect((to.host.as_str(), to.port))
            .await
            .map_err(|_| LaneError::Refused)?;
        Ok(Box::new(stream))
    }
}

/// A source of HTTP that writes down the links it is asked for.
#[derive(Default)]
pub struct Stub {
    /// Hands the transfer to the source itself, not to the core.
    pub managed: bool,
    pub links: Mutex<Vec<String>>,
}

impl Stub {
    pub fn seen(&self) -> Vec<String> {
        self.links.lock().unwrap().clone()
    }
}

#[async_trait]
impl Source for Stub {
    fn id(&self) -> &str {
        "stub"
    }

    fn fit(&self, _req: &Request) -> Fit {
        Fit::Generic
    }

    async fn probe(&self, req: &Request, _lane: &dyn Lane) -> Result<Probe, SourceError> {
        self.links.lock().unwrap().push(req.link.clone());
        Ok(Probe {
            items: Vec::new(),
            resumable: true,
        })
    }

    fn transfer(&self) -> Transfer<'_> {
        if self.managed {
            Transfer::Managed(self)
        } else {
            Transfer::Ranged(self)
        }
    }
}

#[async_trait]
impl RangedSource for Stub {
    async fn open(
        &self,
        req: &Request,
        _item: &Item,
        range: Range<u64>,
        _lane: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        self.links.lock().unwrap().push(req.link.clone());
        Ok(Opened {
            stream: Box::pin(stream::empty()),
            start: range.start,
            size: None,
            validator: None,
        })
    }
}

#[async_trait]
impl ManagedSource for Stub {
    async fn run(
        &self,
        _req: &Request,
        _lanes: &dyn xd_core::lane::Lanes,
        _cx: Managed<'_>,
    ) -> Result<(), SourceError> {
        Ok(())
    }
}

pub fn request(link: &str) -> Request {
    Request {
        link: link.to_owned(),
        ..Request::default()
    }
}

pub fn permanent(error: SourceError) -> String {
    match error {
        SourceError::Permanent(failure) => failure.code,
        other => panic!("{other:?}"),
    }
}
