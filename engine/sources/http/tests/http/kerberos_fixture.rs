//! A web server that asks for `Negotiate` and really checks the ticket: the server side of
//! `sspi::Negotiate` decrypts it with the key of the service, and the final token of mutual
//! authentication is the one `sspi` builds. The lane maps the names of the domain to the fixtures.
use crate::{
    kerberos_kdc::{Kdc, SERVICE},
    ntlm_server::{challenge_reply, file, redirect},
};
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use http_body_util::Full;
use hyper::{
    Request, Response, StatusCode,
    body::Incoming,
    header::{AUTHORIZATION, HeaderValue, RANGE, WWW_AUTHENTICATE},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use secrecy::SecretSlice;
use sspi::{
    BufferType, DataRepresentation, KdcResolution, KerberosConfig, KerberosServerConfig, Negotiate,
    NegotiateConfig, SecurityBuffer, ServerRequestFlags, Sspi, SspiImpl,
    kerberos::ServerProperties,
};
use std::{
    collections::BTreeMap,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::net::{TcpListener, TcpStream};
use xd_core::lane::{Endpoint, Lane, LaneError, Stream};

pub const PATH: &str = "/krb/secret.bin";
pub const HOST: &str = "web.xdl.test";

/// What the server offers and does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `401 Negotiate`, then the file with the final token.
    Negotiate,
    /// `401` with `Negotiate` and `NTLM`.
    Both,
    /// `401 Basic`.
    Basic,
    /// The file with no final token.
    NoFinalToken,
    /// The file with a final token that was changed on the way.
    WrongFinalToken,
    /// `401` to a valid ticket.
    RefuseTicket,
    /// Every request is answered with a redirect to this address.
    Redirect(&'static str),
}

/// One request the server has received.
#[derive(Clone, Debug)]
pub struct Entry {
    pub authorization: Option<String>,
    pub range: Option<String>,
    /// The client of the ticket, when the ticket was good.
    pub principal: Option<String>,
}

pub struct Web {
    pub port: u16,
    entries: Arc<Mutex<Vec<Entry>>>,
}

struct Shared {
    mode: Mode,
    key: Vec<u8>,
    entries: Arc<Mutex<Vec<Entry>>>,
    /// The replay cache of the service, shared by every request as in a real service.
    cache: Arc<Mutex<sspi::kerberos::AuthenticatorsCache>>,
}

impl Web {
    pub async fn start(mode: Mode, kdc: &Kdc) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let entries = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::new(Shared {
            mode,
            key: kdc.service_key(),
            entries: Arc::clone(&entries),
            cache: Arc::default(),
        });
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let shared = Arc::clone(&shared);
                let service = service_fn(move |request| {
                    let reply = answer(&shared, &request);
                    async move { Ok::<_, std::io::Error>(reply) }
                });
                tokio::spawn(http1::Builder::new().serve_connection(TokioIo::new(stream), service));
            }
        });
        Self { port, entries }
    }

    pub fn seen(&self) -> Vec<Entry> {
        self.entries.lock().unwrap().clone()
    }

    /// The requests that sent an `Authorization` header.
    pub fn authorized(&self) -> Vec<Entry> {
        self.seen()
            .into_iter()
            .filter(|entry| entry.authorization.is_some())
            .collect()
    }
}

fn answer(shared: &Shared, request: &Request<Incoming>) -> Response<Full<Bytes>> {
    let header = |name| {
        request
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let (authorization, range) = (header(AUTHORIZATION), header(RANGE));
    let mut entry = Entry {
        authorization: authorization.clone(),
        range: range.clone(),
        principal: None,
    };
    let reply = reply(
        shared,
        authorization.as_deref(),
        range.as_deref(),
        &mut entry,
    );
    shared.entries.lock().unwrap().push(entry);
    reply
}

fn reply(
    shared: &Shared,
    authorization: Option<&str>,
    range: Option<&str>,
    entry: &mut Entry,
) -> Response<Full<Bytes>> {
    if let Mode::Redirect(to) = shared.mode {
        return redirect(to);
    }
    let Some(token) = authorization.and_then(|value| value.strip_prefix("Negotiate ")) else {
        return challenge_reply(match shared.mode {
            Mode::Basic => "Basic realm=\"xdl\"",
            Mode::Both | Mode::RefuseTicket => "Negotiate, NTLM",
            _ => "Negotiate",
        });
    };
    let Some((answer, principal)) = accept(shared, &STANDARD.decode(token).unwrap_or_default())
    else {
        return unauthorized();
    };
    entry.principal = Some(principal);
    match shared.mode {
        Mode::RefuseTicket => return unauthorized(),
        Mode::NoFinalToken => return file(range),
        _ => {}
    }
    let mut answer = answer;
    if shared.mode == Mode::WrongFinalToken {
        let middle = answer.len() / 2;
        answer[middle] ^= 0xff;
    }
    let mut response = file(range);
    response.headers_mut().insert(
        WWW_AUTHENTICATE,
        HeaderValue::from_str(&format!("Negotiate {}", STANDARD.encode(answer))).unwrap(),
    );
    response
}

fn unauthorized() -> Response<Full<Bytes>> {
    let mut response = challenge_reply("Negotiate");
    *response.status_mut() = StatusCode::UNAUTHORIZED;
    response
}

/// The server side of the ticket: the final token and the client it names, or `None` when the
/// ticket is not good.
fn accept(shared: &Shared, token: &[u8]) -> Option<(Vec<u8>, String)> {
    let properties = ServerProperties::new(
        &SERVICE,
        None,
        Duration::from_secs(300),
        Some(SecretSlice::from(shared.key.clone())),
        Arc::clone(&shared.cache),
    )
    .unwrap();
    let kerberos = KerberosConfig::new(KdcResolution::KdcUrl(None), HOST.to_owned());
    let config = NegotiateConfig::new(
        Box::new(KerberosServerConfig {
            kerberos_config: kerberos,
            server_properties: properties,
        }),
        Some("kerberos,!ntlm".to_owned()),
        HOST.to_owned(),
    );
    let mut server = Negotiate::new_server_authorizing_externally(config).unwrap();
    let mut credentials = None;
    let mut input = [SecurityBuffer::new(token.to_vec(), BufferType::Token)];
    let mut output = [SecurityBuffer::new(Vec::new(), BufferType::Token)];
    let builder = server
        .accept_security_context()
        .with_credentials_handle(&mut credentials)
        .with_context_requirements(ServerRequestFlags::MUTUAL_AUTH)
        .with_target_data_representation(DataRepresentation::Native)
        .with_input(&mut input)
        .with_output(&mut output);
    server
        .accept_security_context_impl(builder)
        .ok()?
        .resolve_to_result()
        .ok()?;
    let principal = server.client_principal()?;
    let name = format!("{}@{}", principal.components().join("/"), principal.realm());
    Some((std::mem::take(&mut output[0].buffer), name))
}

/// A lane that knows the names of the domain: each goes to a local port. It keeps every endpoint
/// it was asked to connect to, so a test can tell which connection went through it.
pub struct Domain {
    ports: BTreeMap<String, u16>,
    asked: Mutex<Vec<Endpoint>>,
}

impl Domain {
    pub fn new(names: &[(&str, u16)]) -> Self {
        Self {
            ports: names
                .iter()
                .map(|(name, port)| ((*name).to_owned(), *port))
                .collect(),
            asked: Mutex::new(Vec::new()),
        }
    }

    /// How many connections went to this name.
    pub fn connections_to(&self, host: &str) -> usize {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|endpoint| endpoint.host == host)
            .count()
    }
}

#[async_trait]
impl Lane for Domain {
    fn id(&self) -> &str {
        "domain"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        self.asked.lock().unwrap().push(to.clone());
        let port = self.ports.get(&to.host).ok_or(LaneError::Unreachable)?;
        let stream = TcpStream::connect(("127.0.0.1", *port))
            .await
            .map_err(|_| LaneError::Refused)?;
        Ok(Box::new(stream))
    }
}
