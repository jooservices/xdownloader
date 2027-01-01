//! A connection that stays open for several requests, HTTP/1.1 only.
//!
//! Some sign-ins belong to the connection, not to the request (NTLM): the messages must travel
//! over the same connection, and nothing else may use it in between. A [`Session`] takes the
//! next request only when the body of the answer before has been read.
use bytes::Bytes;
use http_body_util::Full;
use hyper::{Request, Response, body::Incoming, client::conn::http1};
use hyper_util::rt::TokioIo;
use xd_core::{lane::Stream, source::SourceError};

use crate::http::{KEEP_ALIVE, http1_proxy_request, http1_request, interrupted, proxy_checked};

/// One open HTTP/1.1 connection. Opened by [`crate::Client::session`].
pub struct Session {
    sender: http1::SendRequest<Full<Bytes>>,
    /// Plain HTTP through an HTTP proxy: requests have the absolute form.
    proxied: bool,
}

impl Session {
    pub(crate) async fn open(io: Box<dyn Stream>, proxied: bool) -> Result<Self, SourceError> {
        let (sender, connection) = http1::handshake(TokioIo::new(io))
            .await
            .map_err(|_| interrupted())?;
        tokio::spawn(connection);
        Ok(Self { sender, proxied })
    }

    /// Sends the request over the open connection, with `Connection: keep-alive`, and returns the
    /// answer as soon as its head has come. It waits until the body of the answer before has been
    /// read; an answer whose body is dropped unread closes the connection.
    ///
    /// # Errors
    /// The connection is closed or broke before the answer came: the transient error.
    pub async fn send(
        &mut self,
        request: Request<Bytes>,
    ) -> Result<Response<Incoming>, SourceError> {
        let built = if self.proxied {
            http1_proxy_request(&request, KEEP_ALIVE)
        } else {
            http1_request(&request, KEEP_ALIVE)
        };
        self.sender.ready().await.map_err(|_| interrupted())?;
        let response = self
            .sender
            .send_request(built)
            .await
            .map_err(|_| interrupted())?;
        if self.proxied {
            return proxy_checked(response);
        }
        Ok(response)
    }
}
