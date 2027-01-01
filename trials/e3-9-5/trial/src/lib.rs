//! Shared part of the XDWL-194 trial: a tiny HTTP/1.1 client and the HTTP authentication loop.
//! Every candidate only supplies an `Authenticator` (one step of a security handshake).
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

pub struct Conn {
    host: String,
    port: u16,
    reader: BufReader<TcpStream>,
}

impl Conn {
    pub fn open(host: &str, port: u16) -> std::io::Result<Self> {
        let s = TcpStream::connect((host, port))?;
        s.set_read_timeout(Some(Duration::from_secs(20)))?;
        Ok(Self { host: host.to_string(), port, reader: BufReader::new(s) })
    }

    /// One GET on the same connection (keep-alive), optionally with an Authorization header value.
    pub fn get(&mut self, path: &str, auth: Option<&str>) -> std::io::Result<Resp> {
        let mut req = format!("GET {path} HTTP/1.1\r\nHost: {}:{}\r\nUser-Agent: e3-9-5-trial\r\nConnection: keep-alive\r\n", self.host, self.port);
        if let Some(a) = auth {
            req.push_str(&format!("Authorization: {a}\r\n"));
        }
        req.push_str("\r\n");
        self.reader.get_mut().write_all(req.as_bytes())?;
        let mut line = String::new();
        self.reader.read_line(&mut line)?;
        let status: u16 = line.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or_else(|| std::io::Error::other(format!("bad status line {line:?}")))?;
        let mut headers = Vec::new();
        loop {
            line.clear();
            self.reader.read_line(&mut line)?;
            let l = line.trim_end();
            if l.is_empty() {
                break;
            }
            if let Some((k, v)) = l.split_once(':') {
                headers.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
        let len: usize = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
        let mut body = vec![0u8; len];
        self.reader.read_exact(&mut body)?;
        Ok(Resp { status, headers, body })
    }
}

/// One side of a security handshake. `step(None)` makes the first token; `step(Some(t))` answers a server token.
/// `Ok(None)` means: nothing more to send.
pub trait Authenticator {
    fn step(&mut self, server_token: Option<&[u8]>) -> Result<Option<Vec<u8>>, String>;
    /// True when the client context reports "complete" (for Kerberos: the server proved itself, i.e. mutual authentication).
    fn complete(&self) -> bool;
}

pub struct Outcome {
    pub status: u16,
    pub user: String,
    pub body_len: usize,
    pub steps: usize,
    pub complete: bool,
    pub ms: u128,
}

fn token_of(resp: &Resp, scheme: &str) -> Option<Vec<u8>> {
    let v = resp.header("WWW-Authenticate")?;
    let rest = v.strip_prefix(scheme)?.trim();
    if rest.is_empty() { return None; }
    B64.decode(rest).ok()
}

/// The HTTP dance: anonymous request, 401 with the scheme, token, (token)*, 200.
pub fn http_auth(conn: &mut Conn, scheme: &str, path: &str, auth: &mut dyn Authenticator) -> Result<Outcome, String> {
    let t0 = Instant::now();
    let io = |e: std::io::Error| format!("io: {e}");
    let mut resp = conn.get(path, None).map_err(io)?;
    if resp.status != 401 {
        return Err(format!("expected 401 first, got {}", resp.status));
    }
    let offered = resp.header("WWW-Authenticate").unwrap_or("");
    if !offered.to_ascii_lowercase().starts_with(&scheme.to_ascii_lowercase()) {
        return Err(format!("server does not offer {scheme}: {offered:?}"));
    }
    let mut steps = 0;
    let mut server_tok: Option<Vec<u8>> = None;
    loop {
        let out = auth.step(server_tok.as_deref())?;
        steps += 1;
        let Some(tok) = out else { break };
        resp = conn.get(path, Some(&format!("{scheme} {}", B64.encode(tok)))).map_err(io)?;
        if resp.status == 401 {
            server_tok = token_of(&resp, scheme);
            if server_tok.is_none() {
                return Err(format!("refused: 401 without a token (WWW-Authenticate {:?})", resp.header("WWW-Authenticate")));
            }
            continue;
        }
        // 200: a Negotiate server may add its own final token (mutual authentication)
        if let Some(t) = token_of(&resp, scheme) {
            auth.step(Some(&t))?;
            steps += 1;
        }
        break;
    }
    if resp.status != 200 {
        return Err(format!("final status {}", resp.status));
    }
    Ok(Outcome { status: resp.status, user: resp.header("X-Auth-User").unwrap_or("").to_string(), body_len: resp.body.len(), steps, complete: auth.complete(), ms: t0.elapsed().as_millis() })
}

pub struct Args {
    pub mode: String,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub user: String,
    pub pass: String,
}

/// `<mode> <host> <port> <path>`; the account comes from XDL_USER and XDL_PASS (trial accounts only).
pub fn args() -> Args {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 {
        eprintln!("usage: {} <mode> <host> <port> <path>   (env XDL_USER, XDL_PASS)", a[0]);
        std::process::exit(64);
    }
    Args { mode: a[1].clone(), host: a[2].clone(), port: a[3].parse().expect("port"), path: a[4].clone(),
        user: std::env::var("XDL_USER").unwrap_or_default(), pass: std::env::var("XDL_PASS").unwrap_or_default() }
}

pub fn report(name: &str, mode: &str, r: Result<Outcome, String>) -> i32 {
    match r {
        Ok(o) => {
            println!("{name} {mode}: result=ok status={} user={:?} body_bytes={} steps={} context_complete={} ms={}", o.status, o.user, o.body_len, o.steps, o.complete, o.ms);
            0
        }
        Err(e) => {
            println!("{name} {mode}: result=failed error={e}");
            2
        }
    }
}
