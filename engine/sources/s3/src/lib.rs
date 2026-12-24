//! S3 and compatible storage as a source: a link `s3://bucket/key` is probed with the first
//! byte, loaded in ranges, and a folder of the bucket is listed. Every request is signed with
//! Signature V4 when the download has a credential; without one the request is anonymous.
mod list;
mod object;
mod sign;
mod time;
mod wire;
mod xml;

pub use sign::{sign, sign_for};

use async_trait::async_trait;
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use url::Url;
use wire::{Client, Reply, bad_link, checked};
use xd_core::{
    control::{Failure, Secret, SecretError, Secrets},
    lane::Lane,
    source::{Fit, Probe, Request, Source, SourceError, Transfer},
};

/// Where a bucket is. It is saved as a remote and named in `request.options["remote"]`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct S3Remote {
    /// `host` or `host:port` of a compatible server, with `http://` in front when it speaks no
    /// TLS; `None` for Amazon.
    pub endpoint: Option<String>,
    /// For example `eu-west-1`; it is part of the signature.
    pub region: String,
    /// Name of the bucket.
    pub bucket: String,
}

/// The address of the bucket, with a `/` at the end.
fn base(remote: &S3Remote) -> String {
    match &remote.endpoint {
        Some(endpoint) => {
            let endpoint = endpoint.trim_end_matches('/');
            let scheme = if endpoint.contains("://") {
                ""
            } else {
                "https://"
            };
            format!("{scheme}{endpoint}/{}/", remote.bucket)
        }
        None => format!(
            "https://{}.s3.{}.amazonaws.com/",
            remote.bucket, remote.region
        ),
    }
}

fn try_address(remote: &S3Remote, key: &str) -> Option<Url> {
    let parts: Vec<String> = key.split('/').map(sign::encode).collect();
    Url::parse(&format!("{}{}", base(remote), parts.join("/"))).ok()
}

/// The address of `key` in the bucket: `https://bucket.s3.region.amazonaws.com/key` at Amazon,
/// `https://endpoint/bucket/key` at another server. The key may hold any character. A remote
/// whose endpoint is no address gives `https://s3.invalid/`, which no lane can reach.
pub fn address(remote: &S3Remote, key: &str) -> Url {
    try_address(remote, key)
        .unwrap_or_else(|| Url::parse("https://s3.invalid/").expect("a constant address"))
}

/// The remote the download names in `options["remote"]`.
fn remote_of(req: &Request) -> Result<S3Remote, SourceError> {
    let remote: Option<S3Remote> = req
        .options
        .get("remote")
        .and_then(|value| serde_json::from_value(value.clone()).ok());
    remote
        .filter(|remote| try_address(remote, "").is_some())
        .ok_or_else(|| SourceError::Permanent(Failure::new("s3.remote")))
}

/// One address to ask: the signed link, the key it holds and the region of the signature.
pub(crate) struct Target {
    pub(crate) link: Url,
    pub(crate) key: String,
    pub(crate) region: String,
}

/// Loads files of S3 and of servers that speak the same protocol.
pub struct S3 {
    secrets: Arc<dyn Secrets>,
    client: Client,
    clock: fn() -> i64,
}

impl S3 {
    /// Trusts the certificates of the system. A credential of a download is opened with `secrets`.
    pub fn new(secrets: Arc<dyn Secrets>) -> Self {
        Self {
            secrets,
            client: Client::system(),
            clock: system_clock,
        }
    }

    /// Trusts only this certificate (DER), for example the one of a test server.
    ///
    /// # Errors
    /// When the bytes are not a certificate.
    pub fn trusting(secrets: Arc<dyn Secrets>, certificate: &[u8]) -> Result<Self, rustls::Error> {
        Ok(Self {
            secrets,
            client: Client::trusting(certificate)?,
            clock: system_clock,
        })
    }

    /// Takes the time of signatures from `clock`, in Unix seconds.
    #[must_use]
    pub fn with_clock(mut self, clock: fn() -> i64) -> Self {
        self.clock = clock;
        self
    }

    /// The object a link names.
    pub(crate) fn target(&self, req: &Request) -> Result<Target, SourceError> {
        let remote = remote_of(req)?;
        let given = Url::parse(&req.link).map_err(|_| bad_link())?;
        let own_bucket = given
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case(&remote.bucket));
        let key = percent_decode_str(given.path().trim_start_matches('/'))
            .decode_utf8_lossy()
            .into_owned();
        if given.scheme() != "s3" || !own_bucket || key.is_empty() {
            return Err(bad_link());
        }
        Ok(Target {
            link: address(&remote, &key),
            key,
            region: remote.region,
        })
    }

    /// `GET` of the target with the headers, signed when the download has a credential.
    pub(crate) async fn fetch(
        &self,
        req: &Request,
        target: &Target,
        mut headers: Vec<(String, String)>,
        lane: &dyn Lane,
    ) -> Result<Reply, SourceError> {
        if let Some(reference) = &req.credential {
            let opened = self.secrets.open(reference).await.map_err(secret_failure)?;
            let (key_id, key) = opened
                .0
                .split_once(':')
                .ok_or_else(|| SourceError::Permanent(Failure::new("s3.credential")))?;
            let secret = Secret(key.to_owned());
            let at = (self.clock)();
            sign(
                "GET",
                &target.link,
                &mut headers,
                key_id,
                &secret,
                &target.region,
                at,
            );
        }
        let reply = self
            .client
            .get(lane, &target.link, &headers, req.purpose)
            .await?;
        checked(reply, (self.clock)()).await
    }
}

fn system_clock() -> i64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(elapsed.as_secs()).unwrap_or_default()
}

fn secret_failure(error: SecretError) -> SourceError {
    let code = match error {
        SecretError::Locked => "secrets.locked",
        SecretError::Missing => "secrets.missing",
        SecretError::Denied => "secrets.denied",
    };
    SourceError::Permanent(Failure::new(code))
}

#[async_trait]
impl Source for S3 {
    fn id(&self) -> &str {
        "s3"
    }

    fn fit(&self, req: &Request) -> Fit {
        match Url::parse(&req.link) {
            Ok(url) if url.scheme() == "s3" => Fit::Exact,
            _ => Fit::No,
        }
    }

    async fn probe(&self, req: &Request, lane: &dyn Lane) -> Result<Probe, SourceError> {
        self.probe_object(req, lane).await
    }

    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(self)
    }
}
