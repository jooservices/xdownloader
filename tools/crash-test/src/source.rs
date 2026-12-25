//! The server of the file: made from the seed, so every byte is known and no byte is stored.
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

use sha2::{Digest, Sha256};

/// The bytes are made in blocks of this size, each from its own number.
const BLOCK: u64 = 64 * 1024;
const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;

/// The file on the server.
pub struct Source {
    /// The port on 127.0.0.1.
    pub port: u16,
    /// The SHA-256 of the whole file.
    pub sha256: [u8; 32],
}

/// The next number of a stream (SplitMix64).
fn mix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(GOLDEN);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn block(seed: u64, index: u64) -> Vec<u8> {
    let mut state = seed ^ index.wrapping_mul(GOLDEN);
    let mut bytes = Vec::new();
    while bytes.len() < usize::try_from(BLOCK).unwrap_or(0) {
        bytes.extend_from_slice(&mix(&mut state).to_le_bytes());
    }
    bytes
}

/// Gives the bytes `from..to` of the file to `sink`, one block at a time.
fn bytes(
    seed: u64,
    (from, to): (u64, u64),
    sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut at = from;
    while at < to {
        let index = at / BLOCK;
        let start = at - index * BLOCK;
        let end = (to - index * BLOCK).min(BLOCK);
        let data = block(seed, index);
        sink(&data[usize::try_from(start).unwrap_or(0)..usize::try_from(end).unwrap_or(0)])?;
        at = index * BLOCK + end;
    }
    Ok(())
}

fn digest(seed: u64, size: u64) -> [u8; 32] {
    let mut hash = Sha256::new();
    let mut feed = |part: &[u8]| {
        hash.update(part);
        Ok(())
    };
    bytes(seed, (0, size), &mut feed).unwrap_or_default();
    hash.finalize().into()
}

/// Starts the server on a free port of 127.0.0.1; it runs until the process ends.
pub fn start(seed: u64, size: u64) -> io::Result<Source> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || answer(stream, seed, size).unwrap_or_default());
        }
    });
    Ok(Source {
        port,
        sha256: digest(seed, size),
    })
}

/// `Range: bytes=a-b` or `bytes=a-` as the half open range of the file; the whole file without one.
fn wanted(head: &str, size: u64) -> (u64, u64) {
    let range = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("range"))
        .and_then(|(_, value)| value.trim().strip_prefix("bytes="))
        .and_then(|value| value.split_once('-'));
    let Some((first, last)) = range else {
        return (0, size);
    };
    let first = first.parse().unwrap_or(0);
    let end = last
        .parse::<u64>()
        .map_or(size, |last| last.saturating_add(1));
    (first, end.min(size))
}

fn read_head(stream: &mut TcpStream) -> io::Result<String> {
    let mut head = Vec::new();
    let mut chunk = [0_u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        head.extend_from_slice(&chunk[..read]);
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

/// One request: 200, or 206 with a range; 416 when the range starts behind the end.
fn answer(mut stream: TcpStream, seed: u64, size: u64) -> io::Result<()> {
    let head = read_head(&mut stream)?;
    let (from, to) = wanted(&head, size);
    let partial = head
        .lines()
        .any(|line| line.to_ascii_lowercase().starts_with("range:"));
    let status = match (partial, from < to) {
        (false, _) => "200 OK",
        (true, true) => "206 Partial Content",
        (true, false) => "416 Range Not Satisfiable",
    };
    let length = to.saturating_sub(from);
    let text = format!(
        "HTTP/1.1 {status}\r\nAccept-Ranges: bytes\r\nETag: \"crash-{seed}\"\r\n\
         Content-Range: bytes {from}-{}/{size}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n",
        to.saturating_sub(1)
    );
    stream.write_all(text.as_bytes())?;
    if head.starts_with("HEAD") {
        return Ok(());
    }
    bytes(seed, (from, to), &mut |part| stream.write_all(part))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fetch(port: u16, request: &str) -> Vec<u8> {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).unwrap();
        answer
    }

    fn body(answer: &[u8]) -> &[u8] {
        let at = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        &answer[at + 4..]
    }

    fn whole(seed: u64, size: u64) -> Vec<u8> {
        let mut all = Vec::new();
        bytes(seed, (0, size), &mut |part| {
            all.extend_from_slice(part);
            Ok(())
        })
        .unwrap();
        all
    }

    #[test]
    fn it_makes_the_same_bytes_for_the_same_seed_only() {
        assert_eq!(whole(1, 150_000), whole(1, 150_000));
        assert_ne!(whole(1, 150_000), whole(2, 150_000));
        assert_eq!(whole(1, 150_000).len(), 150_000);
    }

    #[test]
    fn it_gives_a_range_that_crosses_a_block() {
        let all = whole(5, 200_000);
        let mut part = Vec::new();
        bytes(5, (65_000, 140_000), &mut |bytes| {
            part.extend_from_slice(bytes);
            Ok(())
        })
        .unwrap();
        assert_eq!(part, &all[65_000..140_000]);
    }

    #[test]
    fn it_serves_the_whole_file_and_its_digest() {
        let source = start(3, 100_000).unwrap();
        let answer = fetch(source.port, "GET /a HTTP/1.1\r\n\r\n");
        assert!(answer.starts_with(b"HTTP/1.1 200 OK"));
        assert_eq!(body(&answer), whole(3, 100_000));
        let hash: [u8; 32] = Sha256::digest(body(&answer)).into();
        assert_eq!(hash, source.sha256);
    }

    #[test]
    fn it_serves_ranges() {
        let source = start(3, 100_000).unwrap();
        let all = whole(3, 100_000);
        let closed = fetch(source.port, "GET /a HTTP/1.1\r\nRange: bytes=10-19\r\n\r\n");
        assert!(closed.starts_with(b"HTTP/1.1 206"));
        assert_eq!(body(&closed), &all[10..20]);
        let open = fetch(
            source.port,
            "GET /a HTTP/1.1\r\nrange: bytes=99990-\r\n\r\n",
        );
        assert_eq!(body(&open), &all[99_990..]);
        let loose = fetch(source.port, "GET /a HTTP/1.1\r\nRange: lines=1\r\n\r\n");
        assert!(loose.starts_with(b"HTTP/1.1 206"));
        assert_eq!(body(&loose), all);
    }

    #[test]
    fn it_refuses_a_range_behind_the_end_and_gives_no_body_to_head() {
        let source = start(3, 1000).unwrap();
        let behind = fetch(source.port, "GET /a HTTP/1.1\r\nRange: bytes=5000-\r\n\r\n");
        assert!(behind.starts_with(b"HTTP/1.1 416"));
        assert!(body(&behind).is_empty());
        let head = fetch(source.port, "HEAD /a HTTP/1.1\r\n\r\n");
        assert!(head.starts_with(b"HTTP/1.1 200"));
        assert!(body(&head).is_empty());
    }

    #[test]
    fn it_answers_a_request_that_stops_before_the_end_of_its_head() {
        let source = start(3, 1000).unwrap();
        assert!(fetch(source.port, "GET /a").starts_with(b"HTTP/1.1 200"));
    }
}
