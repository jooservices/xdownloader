//! One message to a Kerberos KDC over TCP, through the lane.
use crate::{connect, interrupted};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use xd_core::{
    lane::{Endpoint, Lane},
    source::{Purpose, SourceError},
};

/// The largest answer of a KDC that is accepted.
const LIMIT: usize = 1 << 20;

/// Sends `framed` (the message with its 4 bytes of length, as the Kerberos library hands it) on a
/// new connection to `kdc` and returns the answer with its 4 bytes of length.
///
/// # Errors
/// `interrupted` when the KDC cannot be reached, closes early or announces more than 1 MiB.
pub async fn exchange(
    lane: &dyn Lane,
    kdc: &Endpoint,
    framed: &[u8],
) -> Result<Vec<u8>, SourceError> {
    let mut stream =
        connect(lane, kdc, Purpose::User)
            .await
            .map_err(|failure| match failure.code.as_str() {
                "network.unreachable" | "network.refused" => interrupted(),
                _ => SourceError::Permanent(failure),
            })?;
    stream.write_all(framed).await.map_err(|_| interrupted())?;
    stream.flush().await.map_err(|_| interrupted())?;
    let mut length = [0_u8; 4];
    stream
        .read_exact(&mut length)
        .await
        .map_err(|_| interrupted())?;
    let size = usize::try_from(u32::from_be_bytes(length)).map_err(|_| interrupted())?;
    if size > LIMIT {
        return Err(interrupted());
    }
    let mut answer = vec![0_u8; 4 + size];
    answer[..4].copy_from_slice(&length);
    stream
        .read_exact(&mut answer[4..])
        .await
        .map_err(|_| interrupted())?;
    Ok(answer)
}
