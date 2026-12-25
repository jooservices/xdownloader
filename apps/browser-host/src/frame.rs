//! One message of native messaging: 4 bytes of length in the byte order of the computer, then JSON.
use std::fmt;
use std::io;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The largest message to the browser.
pub const TO_BROWSER_MAX: usize = 1_000_000;
/// The largest message from the browser.
pub const FROM_BROWSER_MAX: usize = 64_000_000;

/// Why a message could not be read or written.
#[derive(Debug)]
pub enum FrameError {
    /// The stream broke, also in the middle of a message.
    Io(io::Error),
    /// The message is longer than the limit; the stream cannot be used any more.
    TooBig(usize),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(why) => write!(f, "the stream broke ({why})"),
            Self::TooBig(size) => write!(f, "a message of {size} bytes is too big"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<io::Error> for FrameError {
    fn from(why: io::Error) -> Self {
        Self::Io(why)
    }
}

/// Reads the next message; `None` when the stream ended before a new message began.
///
/// # Errors
/// `FrameError::TooBig` above `max`, `FrameError::Io` for a stream that ends inside a message.
pub async fn read<R: AsyncRead + Unpin>(
    input: &mut R,
    max: usize,
) -> Result<Option<Vec<u8>>, FrameError> {
    let mut head = [0_u8; 4];
    let first = input.read(&mut head[..1]).await?;
    if first == 0 {
        return Ok(None);
    }
    input.read_exact(&mut head[1..]).await?;
    let size = usize::try_from(u32::from_ne_bytes(head)).unwrap_or(usize::MAX);
    if size > max {
        return Err(FrameError::TooBig(size));
    }
    let mut body = vec![0_u8; size];
    input.read_exact(&mut body).await?;
    Ok(Some(body))
}

/// Writes one message and flushes it.
///
/// # Errors
/// `FrameError::TooBig` above `max` (nothing is written), `FrameError::Io` for a broken stream.
pub async fn write<W: AsyncWrite + Unpin>(
    output: &mut W,
    body: &[u8],
    max: usize,
) -> Result<(), FrameError> {
    if body.len() > max {
        return Err(FrameError::TooBig(body.len()));
    }
    let size = u32::try_from(body.len()).unwrap_or(u32::MAX);
    output.write_all(&size.to_ne_bytes()).await?;
    output.write_all(body).await?;
    output.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framed(body: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(body.len()).unwrap().to_ne_bytes().to_vec();
        out.extend_from_slice(body);
        out
    }

    #[tokio::test]
    async fn a_message_is_read_and_the_end_is_none() {
        let mut data = framed(b"{}");
        data.extend(framed(b"[1]"));
        let mut input = data.as_slice();
        assert_eq!(read(&mut input, 10).await.unwrap().unwrap(), b"{}");
        assert_eq!(read(&mut input, 10).await.unwrap().unwrap(), b"[1]");
        assert!(read(&mut input, 10).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_message_over_the_limit_is_refused() {
        let data = framed(b"12345");
        let error = read(&mut data.as_slice(), 4).await.unwrap_err();
        assert!(matches!(error, FrameError::TooBig(5)));
        assert_eq!(error.to_string(), "a message of 5 bytes is too big");
    }

    #[tokio::test]
    async fn a_stream_that_ends_inside_a_message_is_an_error() {
        let cut_length = [1_u8, 0];
        assert!(matches!(
            read(&mut cut_length.as_slice(), 9).await,
            Err(FrameError::Io(_))
        ));
        let mut cut_body = framed(b"abcd");
        cut_body.truncate(6);
        let error = read(&mut cut_body.as_slice(), 9).await.unwrap_err();
        assert!(error.to_string().starts_with("the stream broke"));
    }

    #[tokio::test]
    async fn a_message_is_written_with_its_length() {
        let mut out = Vec::new();
        write(&mut out, b"{\"a\":1}", 100).await.unwrap();
        assert_eq!(out, framed(b"{\"a\":1}"));
    }

    #[tokio::test]
    async fn a_message_over_the_limit_is_not_written() {
        let mut out = Vec::new();
        let error = write(&mut out, b"12345", 4).await.unwrap_err();
        assert!(matches!(error, FrameError::TooBig(5)));
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn a_closed_output_is_an_error() {
        let (mut closed, other) = tokio::io::duplex(1);
        drop(other);
        assert!(matches!(
            write(&mut closed, b"{}", 100).await,
            Err(FrameError::Io(_))
        ));
    }

    #[test]
    fn the_limits_are_the_values_of_the_ticket() {
        assert_eq!(TO_BROWSER_MAX, 1_000_000);
        assert_eq!(FROM_BROWSER_MAX, 64_000_000);
    }
}
