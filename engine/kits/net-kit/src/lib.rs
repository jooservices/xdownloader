//! One rule for every outgoing connection.

mod address;
mod http;
mod kdc;
mod listing;
mod proxy;
mod redirect;
mod session;
mod tls;
mod tunnel;
mod udp;

use futures_util::{FutureExt, StreamExt, future::BoxFuture, stream::FuturesUnordered};
use std::{net::IpAddr, time::Duration};
use tokio::time::{Sleep, sleep};
use xd_core::{
    control::Failure,
    lane::{Endpoint, Lane, LaneError, Stream},
    source::{Purpose, Request},
};

pub use address::is_private;
pub use http::{Client, bad_link, connect_error, interrupted, system_certificates};
pub use kdc::exchange;
pub use listing::{ListedEntry, Listing, PAGE, page, parse_list, parse_mlsd};
pub use proxy::{PROXY_OPTION, Proxy, ProxyKind, is_bypassed, proxy_of};
pub use redirect::next_hop;
pub use session::Session;
pub use tls::{InsecureTls, TLS_OPTION, TlsOptions, insecure_tls_of, insecure_tls_value};
pub use udp::bind_udp;

/// Key in `Request::options` that asks for the connection of a browser.
pub const BROWSER_LIKE_OPTION: &str = "browser_like";

/// `true` only when `options["browser_like"]` is the JSON value `true`; anything else, or no key,
/// is the normal connection.
#[must_use]
pub fn is_browser_like(req: &Request) -> bool {
    req.options
        .get(BROWSER_LIKE_OPTION)
        .is_some_and(|value| value.as_bool() == Some(true))
}

const STAGGER: Duration = Duration::from_millis(250);

/// Opens a connection through the selected lane, only to addresses it resolved.
pub async fn connect(
    lane: &dyn Lane,
    to: &Endpoint,
    purpose: Purpose,
) -> Result<Box<dyn Stream>, Failure> {
    let addresses = resolve(lane, to, purpose).await?;
    race_addresses(lane, to, &addresses).await
}

/// A host that names the home network is refused for a page, without any lookup.
///
/// # Errors
/// `network.private_address`.
pub fn refuse_private_host(host: &str, purpose: Purpose) -> Result<(), Failure> {
    if purpose == Purpose::Page && http::is_private_host(host) {
        return Err(private_address());
    }
    Ok(())
}

/// Looks the name of `to` up through the lane. A page never gets a private address, also not by
/// a name. An empty answer means that the lane looks names up itself when it connects.
///
/// # Errors
/// `network.private_address` for a page, `network.unreachable` when nothing is left, or the
/// failure of the lane.
pub async fn resolve(
    lane: &dyn Lane,
    to: &Endpoint,
    purpose: Purpose,
) -> Result<Vec<IpAddr>, Failure> {
    if let Ok(address) = to.host.parse::<IpAddr>() {
        return checked_addresses(vec![address], purpose);
    }
    if purpose == Purpose::Page && is_localhost(&to.host) {
        return Err(private_address());
    }
    let resolved = lane.lookup(&to.host).await.map_err(lane_failure)?;
    match resolved {
        Some(addresses) => checked_addresses(addresses, purpose),
        None => Ok(Vec::new()),
    }
}

fn checked_addresses(addresses: Vec<IpAddr>, purpose: Purpose) -> Result<Vec<IpAddr>, Failure> {
    let mut allowed = Vec::new();
    let mut refused = false;
    for address in addresses {
        if purpose == Purpose::Page && is_private(address) {
            refused = true;
        } else {
            allowed.push(address);
        }
    }
    if allowed.is_empty() {
        return Err(if refused {
            private_address()
        } else {
            Failure::new("network.unreachable")
        });
    }
    Ok(allowed)
}

async fn race_addresses(
    lane: &dyn Lane,
    original: &Endpoint,
    addresses: &[IpAddr],
) -> Result<Box<dyn Stream>, Failure> {
    if addresses.is_empty() {
        return lane.connect(original).await.map_err(lane_failure);
    }
    let mut attempts: FuturesUnordered<BoxFuture<'_, Result<Box<dyn Stream>, LaneError>>> =
        FuturesUnordered::new();
    let mut next_address = 0;
    let mut last_error = LaneError::Unreachable;
    push_attempt(&mut attempts, lane, addresses[next_address], original.port);
    next_address += 1;
    let mut stagger = Box::pin(sleep(STAGGER));

    loop {
        match next_attempt(&mut attempts, &mut stagger, next_address, addresses.len()).await {
            Attempt::Connected(stream) => return Ok(stream),
            Attempt::Failed(error) => last_error = error,
            Attempt::StartNext => {
                push_attempt(&mut attempts, lane, addresses[next_address], original.port);
                next_address += 1;
                stagger = Box::pin(sleep(STAGGER));
            }
            Attempt::Done => return Err(lane_failure(last_error)),
        }
    }
}

enum Attempt {
    Connected(Box<dyn Stream>),
    Failed(LaneError),
    StartNext,
    Done,
}

async fn next_attempt<'a>(
    attempts: &mut FuturesUnordered<BoxFuture<'a, Result<Box<dyn Stream>, LaneError>>>,
    stagger: &mut std::pin::Pin<Box<Sleep>>,
    next_address: usize,
    total: usize,
) -> Attempt {
    if attempts.is_empty() && next_address == total {
        return Attempt::Done;
    }
    if next_address < total {
        tokio::select! {
            result = attempts.next(), if !attempts.is_empty() => result.map_or(Attempt::Done, attempt_result),
            _ = stagger.as_mut() => Attempt::StartNext,
        }
    } else {
        attempts.next().await.map_or(Attempt::Done, attempt_result)
    }
}

fn attempt_result(result: Result<Box<dyn Stream>, LaneError>) -> Attempt {
    match result {
        Ok(stream) => Attempt::Connected(stream),
        Err(error) => Attempt::Failed(error),
    }
}

fn push_attempt<'a>(
    attempts: &mut FuturesUnordered<BoxFuture<'a, Result<Box<dyn Stream>, LaneError>>>,
    lane: &'a dyn Lane,
    address: IpAddr,
    port: u16,
) {
    let endpoint = Endpoint {
        host: address.to_string(),
        port,
    };
    attempts.push(async move { lane.connect(&endpoint).await }.boxed());
}

pub(crate) fn is_localhost(host: &str) -> bool {
    host.trim_end_matches('.').eq_ignore_ascii_case("localhost")
}

pub(crate) fn private_address() -> Failure {
    Failure::new("network.private_address")
}

fn lane_failure(error: LaneError) -> Failure {
    let code = match error {
        LaneError::Unreachable => "network.unreachable",
        LaneError::Refused => "network.refused",
        LaneError::QuotaUsed => "lane.quota_used",
    };
    Failure::new(code)
}
