//! One POST with a JSON body over the lane, one try.
use crate::NotifyError;
use crate::link::{Link, open, unavailable};
use crate::outcome::Answer;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::Request;
use hyper::client::conn::http1;
use hyper::header::{CONTENT_TYPE, HOST};
use hyper_util::rt::TokioIo;
use std::time::Duration;
use xd_core::lane::Lane;

/// The longest the whole exchange may take.
const LIMIT: Duration = Duration::from_secs(15);
/// The most of an answer that is read; a service that sends more is not a chat service.
const MOST: usize = 64 * 1024;

fn broken<E>(_: E) -> NotifyError {
    unavailable("network.broken")
}

/// Sends `body` as JSON to `path` of the server; the answer is not judged here.
pub(crate) async fn post(
    lane: &dyn Lane,
    link: &Link,
    host: &str,
    path: &str,
    body: &serde_json::Value,
) -> Result<Answer, NotifyError> {
    let request = Request::post(path)
        .header(HOST, host)
        .header(CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(body.to_string())))
        .map_err(|_| NotifyError::Blocked {
            detail: Some("notify.address".to_owned()),
        })?;
    let exchange = async {
        let stream = open(lane, link).await?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
            .await
            .map_err(broken)?;
        tokio::spawn(connection);
        let response = sender.send_request(request).await.map_err(broken)?;
        let status = response.status().as_u16();
        let body = Limited::new(response.into_body(), MOST)
            .collect()
            .await
            .map_err(|_| unavailable("network.broken"))?;
        let text = String::from_utf8_lossy(&body.to_bytes()).into_owned();
        Ok(Answer { status, body: text })
    };
    tokio::time::timeout(LIMIT, exchange)
        .await
        .unwrap_or_else(|_| Err(unavailable("network.timeout")))
}
