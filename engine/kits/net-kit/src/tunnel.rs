//! Proxy tunnel handshakes: HTTP `CONNECT`, SOCKS5 (RFC 1928), and SOCKS4a.
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::{Buf, Bytes};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use xd_core::{control::Failure, lane::Endpoint, source::SourceError};

use crate::http::interrupted;

/// Maximum bytes read for an HTTP `CONNECT` response head before rejecting the proxy.
const MAX_CONNECT_HEAD: usize = 16 * 1024;

/// A stream that replays already-buffered bytes before reading from the underlying stream.
pub(crate) struct PrefixedStream<S> {
    prefix: Bytes,
    inner: S,
}

impl<S> PrefixedStream<S> {
    pub(crate) fn new(prefix: Bytes, inner: S) -> Self {
        Self { prefix, inner }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for PrefixedStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if !self.prefix.is_empty() {
            let take = self.prefix.len().min(buf.remaining());
            buf.put_slice(&self.prefix[..take]);
            self.prefix.advance(take);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for PrefixedStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

fn proxy_refused() -> SourceError {
    SourceError::Permanent(Failure::new("proxy.refused"))
}

fn proxy_sign_in() -> SourceError {
    SourceError::Permanent(Failure::new("proxy.sign_in"))
}

fn connect_authority(target: &Endpoint) -> String {
    if target.host.contains(':') {
        format!("[{}]:{}", target.host, target.port)
    } else {
        format!("{}:{}", target.host, target.port)
    }
}

/// Establishes an HTTP `CONNECT` tunnel to `target` over `stream`.
pub(crate) async fn http_connect<S>(
    mut stream: S,
    target: &Endpoint,
) -> Result<PrefixedStream<S>, SourceError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let authority = connect_authority(target);
    let request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|_| interrupted())?;
    stream.flush().await.map_err(|_| interrupted())?;
    let (head, leftover) = read_connect_head(&mut stream).await?;
    check_connect_status(&head)?;
    Ok(PrefixedStream::new(leftover, stream))
}

async fn read_connect_head<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<(Vec<u8>, Bytes), SourceError> {
    let mut buf = Vec::with_capacity(256);
    let mut chunk = [0_u8; 512];
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let leftover = Bytes::copy_from_slice(&buf[pos + 4..]);
            buf.truncate(pos);
            return Ok((buf, leftover));
        }
        if buf.len() >= MAX_CONNECT_HEAD {
            return Err(proxy_refused());
        }
        let n = stream.read(&mut chunk).await.map_err(|_| interrupted())?;
        if n == 0 {
            return Err(interrupted());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn check_connect_status(head: &[u8]) -> Result<(), SourceError> {
    let first = head
        .split(|&b| b == b'\r' || b == b'\n')
        .next()
        .unwrap_or(&[]);
    let line = std::str::from_utf8(first).map_err(|_| proxy_refused())?;
    let mut parts = line.split_whitespace();
    let version = parts.next().ok_or_else(proxy_refused)?;
    if !version.starts_with("HTTP/") {
        return Err(proxy_refused());
    }
    let code: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(proxy_refused)?;
    match code {
        200..=299 => Ok(()),
        407 => Err(proxy_sign_in()),
        _ => Err(proxy_refused()),
    }
}

/// Establishes a SOCKS5 `CONNECT` tunnel (RFC 1928, no authentication) to `target`.
pub(crate) async fn socks5_connect<S>(mut stream: S, target: &Endpoint) -> Result<S, SourceError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    stream
        .write_all(&[0x05, 0x01, 0x00])
        .await
        .map_err(|_| interrupted())?;
    stream.flush().await.map_err(|_| interrupted())?;
    let mut greet = [0_u8; 2];
    stream
        .read_exact(&mut greet)
        .await
        .map_err(|_| interrupted())?;
    check_socks5_method(greet)?;
    let req = socks5_request(target)?;
    stream.write_all(&req).await.map_err(|_| interrupted())?;
    stream.flush().await.map_err(|_| interrupted())?;
    read_socks5_reply(&mut stream).await?;
    Ok(stream)
}

fn check_socks5_method(reply: [u8; 2]) -> Result<(), SourceError> {
    if reply[0] != 0x05 {
        return Err(proxy_refused());
    }
    match reply[1] {
        0x00 => Ok(()),
        0x02 => Err(proxy_sign_in()),
        _ => Err(proxy_refused()),
    }
}

fn socks5_request(target: &Endpoint) -> Result<Vec<u8>, SourceError> {
    let mut out = vec![0x05, 0x01, 0x00];
    match target.host.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => {
            out.push(0x01);
            out.extend_from_slice(&v4.octets());
        }
        Ok(IpAddr::V6(v6)) => {
            out.push(0x04);
            out.extend_from_slice(&v6.octets());
        }
        Err(_) => {
            let len = u8::try_from(target.host.len()).map_err(|_| proxy_refused())?;
            out.push(0x03);
            out.push(len);
            out.extend_from_slice(target.host.as_bytes());
        }
    }
    out.extend_from_slice(&target.port.to_be_bytes());
    Ok(out)
}

async fn read_socks5_reply<S: AsyncRead + Unpin>(stream: &mut S) -> Result<(), SourceError> {
    let mut head = [0_u8; 4];
    stream
        .read_exact(&mut head)
        .await
        .map_err(|_| interrupted())?;
    if head[0] != 0x05 || head[1] != 0x00 {
        return Err(proxy_refused());
    }
    let drain = match head[3] {
        0x01 => 6,
        0x04 => 18,
        0x03 => {
            let mut len = [0_u8; 1];
            stream
                .read_exact(&mut len)
                .await
                .map_err(|_| interrupted())?;
            usize::from(len[0]) + 2
        }
        _ => return Err(proxy_refused()),
    };
    let mut tail = vec![0_u8; drain];
    stream
        .read_exact(&mut tail)
        .await
        .map_err(|_| interrupted())?;
    Ok(())
}

/// Establishes a SOCKS4 / SOCKS4a `CONNECT` tunnel to `target`.
pub(crate) async fn socks4_connect<S>(mut stream: S, target: &Endpoint) -> Result<S, SourceError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let req = socks4_request(target)?;
    stream.write_all(&req).await.map_err(|_| interrupted())?;
    stream.flush().await.map_err(|_| interrupted())?;
    let mut reply = [0_u8; 8];
    stream
        .read_exact(&mut reply)
        .await
        .map_err(|_| interrupted())?;
    if reply[0] != 0x00 || reply[1] != 0x5a {
        return Err(proxy_refused());
    }
    Ok(stream)
}

fn socks4_request(target: &Endpoint) -> Result<Vec<u8>, SourceError> {
    let mut out = vec![0x04, 0x01];
    out.extend_from_slice(&target.port.to_be_bytes());
    if let Ok(v4) = target.host.parse::<Ipv4Addr>() {
        out.extend_from_slice(&v4.octets());
        out.push(0x00);
        return Ok(out);
    }
    if target.host.parse::<IpAddr>().is_ok() {
        return Err(proxy_refused());
    }
    out.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x00]);
    out.extend_from_slice(target.host.as_bytes());
    out.push(0x00);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    fn ep(host: &str, port: u16) -> Endpoint {
        Endpoint {
            host: host.to_owned(),
            port,
        }
    }

    fn code(err: SourceError) -> String {
        match err {
            SourceError::Permanent(f) => f.code,
            other => panic!("expected Permanent, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn http_connect_preserves_buffered_bytes_and_handles_ipv6() {
        let (client, mut server) = duplex(256);
        let srv = tokio::spawn(async move {
            let mut req = [0_u8; 128];
            let n = server.read(&mut req).await.unwrap();
            assert!(
                String::from_utf8_lossy(&req[..n]).starts_with("CONNECT [::1]:443 HTTP/1.1\r\n")
            );
            server
                .write_all(b"HTTP/1.1 200 OK\r\n\r\nHELLO")
                .await
                .unwrap();
        });
        let mut tunnel = http_connect(client, &ep("::1", 443)).await.unwrap();
        let mut got = [0_u8; 5];
        tunnel.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"HELLO");
        srv.await.unwrap();
    }

    #[tokio::test]
    async fn http_connect_rejects_bad_status_and_oversized_head() {
        let (client, mut server) = duplex(128);
        tokio::spawn(async move {
            let mut req = [0_u8; 128];
            let _ = server.read(&mut req).await;
            let _ = server.write_all(b"NOTHTTP\r\n\r\n").await;
        });
        let err = http_connect(client, &ep("a.test", 443))
            .await
            .err()
            .unwrap();
        assert_eq!(code(err), "proxy.refused");

        let (client, mut server) = duplex(32 * 1024);
        tokio::spawn(async move {
            let mut req = [0_u8; 128];
            let _ = server.read(&mut req).await;
            let _ = server.write_all(&vec![b'A'; MAX_CONNECT_HEAD + 1024]).await;
        });
        let err = http_connect(client, &ep("a.test", 443))
            .await
            .err()
            .unwrap();
        assert_eq!(code(err), "proxy.refused");
    }

    #[tokio::test]
    async fn socks5_encodes_domain_and_ipv6_and_drains_bound_domain() {
        let (client, mut server) = duplex(256);
        let srv = tokio::spawn(async move {
            let mut g = [0_u8; 3];
            server.read_exact(&mut g).await.unwrap();
            assert_eq!(g, [5, 1, 0]);
            server.write_all(&[5, 0]).await.unwrap();
            let mut req = [0_u8; 13];
            server.read_exact(&mut req).await.unwrap();
            assert_eq!(&req[..5], &[5, 1, 0, 3, 6]);
            assert_eq!(&req[5..11], b"a.test");
            assert_eq!(&req[11..13], &443_u16.to_be_bytes());
            server
                .write_all(&[5, 0, 0, 3, 4, b'h', b'o', b's', b't', 0, 80])
                .await
                .unwrap();
        });
        assert!(socks5_connect(client, &ep("a.test", 443)).await.is_ok());
        srv.await.unwrap();

        let v6_req = socks5_request(&ep("::1", 443)).unwrap();
        assert_eq!(v6_req[3], 0x04);
        assert_eq!(v6_req.len(), 4 + 16 + 2);
    }

    #[test]
    fn socks4_supports_domain_and_refuses_ipv6() {
        let req = socks4_request(&ep("a.test", 80)).unwrap();
        assert_eq!(&req[4..9], &[0, 0, 0, 1, 0]);
        assert!(req.ends_with(b"a.test\0"));
        assert_eq!(
            code(socks4_request(&ep("::1", 80)).unwrap_err()),
            "proxy.refused"
        );
    }
}
