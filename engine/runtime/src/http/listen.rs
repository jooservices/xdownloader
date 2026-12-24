//! Where the engine listens. By default it is `127.0.0.1` on the first free port from 17480 to
//! 17489. A staging run names the address itself; an address that other devices can reach is
//! refused unless the owner said that they may.
use std::net::SocketAddr;

use tokio::net::TcpListener;

use crate::{LAST_PORT, StartError};

/// An address named by the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listen {
    /// The address and the port; the port is the only one that is tried.
    pub address: SocketAddr,
    /// The owner agrees that other devices may connect, when the address is not a loopback address.
    pub allow_remote: bool,
}

impl Listen {
    /// Whether other devices can reach it.
    fn is_remote(&self) -> bool {
        !self.address.ip().is_loopback()
    }

    /// Whether the guard must accept a `Host` that is not local: only for an address that the
    /// owner opened to other devices.
    #[must_use]
    pub fn opens_to_others(&self) -> bool {
        self.is_remote() && self.allow_remote
    }
}

/// Opens the port. Without an address of the owner: `127.0.0.1` and the first free port from
/// `first` to 17489. With one: exactly that address, and nothing else is tried.
///
/// # Errors
/// [`StartError::NotLocal`] when the address is not a loopback address and the owner did not allow
/// it, [`StartError::Listen`] when it cannot be opened, [`StartError::PortTaken`] when no port of
/// the range is free.
pub(crate) async fn bind(
    first: u16,
    listen: Option<Listen>,
) -> Result<(TcpListener, u16), StartError> {
    let Some(listen) = listen else {
        return scan(first).await;
    };
    if listen.is_remote() && !listen.allow_remote {
        return Err(StartError::NotLocal(listen.address));
    }
    let listener = TcpListener::bind(listen.address)
        .await
        .map_err(StartError::Listen)?;
    let port = listener
        .local_addr()
        .map_or(listen.address.port(), |opened| opened.port());
    Ok((listener, port))
}

async fn scan(first: u16) -> Result<(TcpListener, u16), StartError> {
    for port in first..=LAST_PORT.max(first) {
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
            return Ok((listener, port));
        }
    }
    Err(StartError::PortTaken)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, allow_remote: bool) -> Listen {
        Listen {
            address: text.parse().unwrap(),
            allow_remote,
        }
    }

    #[tokio::test]
    async fn without_an_address_the_port_asked_for_is_taken_when_it_is_free() {
        let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let (listener, got) = bind(port, None).await.unwrap();
        assert_eq!(got, port);
        assert_eq!(listener.local_addr().unwrap().port(), port);
    }

    #[tokio::test]
    async fn a_range_with_no_free_port_is_reported() {
        // Held by this test, or by another program: either way no port is free.
        let _held = TcpListener::bind(("127.0.0.1", LAST_PORT)).await;
        assert!(matches!(
            bind(LAST_PORT, None).await,
            Err(StartError::PortTaken)
        ));
    }

    #[tokio::test]
    async fn a_loopback_address_is_opened_as_named() {
        let (listener, port) = bind(0, Some(at("127.0.0.1:0", false))).await.unwrap();
        assert_eq!(listener.local_addr().unwrap().port(), port);
        assert_ne!(port, 0);
        let listen = at("[::1]:0", false);
        assert!(!listen.opens_to_others());
    }

    #[tokio::test]
    async fn an_address_for_others_needs_the_word_of_the_owner() {
        let refused = bind(0, Some(at("0.0.0.0:0", false))).await;
        assert!(matches!(refused, Err(StartError::NotLocal(a)) if a.port() == 0));
        assert!(!at("0.0.0.0:0", false).opens_to_others());
        assert!(at("0.0.0.0:0", true).opens_to_others());
        let (_listener, port) = bind(0, Some(at("0.0.0.0:0", true))).await.unwrap();
        assert_ne!(port, 0);
        assert!(!at("127.0.0.1:0", true).opens_to_others());
    }

    #[tokio::test]
    async fn an_address_that_is_taken_is_reported() {
        let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = taken.local_addr().unwrap().to_string();
        let again = bind(0, Some(at(&address, false))).await;
        assert!(matches!(again, Err(StartError::Listen(_))));
    }
}
