//! NTLM sign-in (XDWL-198): every connection signs in on its own, the password is sent once.
use crate::{
    common::{TcpLane, collect, only_item, open_with, request},
    ntlm_server::{Entry, Mode, NtlmServer, PASSWORD, PATH, SIZE, Seen, WRONG, content},
};
use async_trait::async_trait;
use futures_util::future::join_all;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use xd_core::{
    control::{Secret, SecretError, Secrets},
    source::{Item, Request, Source, SourceError},
};
use xd_source_http::HttpSource;
use xd_test_kit::{Act, FakeServer};

/// A store that gives the text it holds now, and records every reference it was asked for.
pub struct Vault {
    text: Mutex<Result<String, SecretError>>,
    asked: Mutex<Vec<String>>,
}

impl Vault {
    pub fn holding(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: Mutex::new(Ok(text.to_owned())),
            asked: Mutex::new(Vec::new()),
        })
    }

    pub fn failing(error: SecretError) -> Arc<Self> {
        Arc::new(Self {
            text: Mutex::new(Err(error)),
            asked: Mutex::new(Vec::new()),
        })
    }

    /// The references the store was asked for.
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    pub fn set(&self, text: &str) {
        *self.text.lock().unwrap() = Ok(text.to_owned());
    }
}

#[async_trait]
impl Secrets for Vault {
    async fn open(&self, reference: &str) -> Result<Secret, SecretError> {
        self.asked.lock().unwrap().push(reference.to_owned());
        self.text.lock().unwrap().clone().map(Secret)
    }

    async fn put(&self, name: &str, _: Secret) -> Result<String, SecretError> {
        Ok(name.to_owned())
    }

    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Ok(())
    }
}

const ALICE: &str = "XDL\\alice:Passw0rd!x1";
const WRONG_TEXT: &str = "XDL\\alice:Wr0ngPass!9";

fn signing(vault: &Arc<Vault>) -> HttpSource {
    HttpSource::new().with_secrets(Arc::clone(vault) as Arc<dyn Secrets>)
}

fn with_credential(link: &str) -> Request {
    Request {
        credential: Some("site/xdl".to_owned()),
        ..request(link)
    }
}

pub fn code(error: SourceError) -> String {
    match error {
        SourceError::AuthRequired => "source.sign_in".to_owned(),
        SourceError::Permanent(failure) => failure.code,
        other => panic!("{other:?}"),
    }
}

/// The entries of the connections that sent a message of the sign-in, by connection.
fn signed_connections(server: &NtlmServer) -> BTreeMap<usize, Vec<Entry>> {
    let mut by_connection: BTreeMap<usize, Vec<Entry>> = BTreeMap::new();
    for entry in server.seen() {
        by_connection
            .entry(entry.connection)
            .or_default()
            .push(entry);
    }
    by_connection.retain(|_, entries| entries.iter().any(|e| e.seen == Seen::Negotiate));
    by_connection
}

async fn probed(source: &HttpSource, req: &Request) -> Item {
    only_item(source.probe(req, &TcpLane).await.unwrap())
}

#[tokio::test]
async fn four_parts_sign_in_each_on_its_own_connection_and_the_file_is_right_ac1() {
    let server = NtlmServer::start().await;
    let vault = Vault::holding(ALICE);
    let source = signing(&vault);
    let req = with_credential(&server.link());
    let item = probed(&source, &req).await;
    assert_eq!(item.size, Some(SIZE));
    let after_probe = server.seen().len();

    let parts = [0..250, 250..500, 500..750, 750..1000];
    let opened = join_all(
        parts
            .iter()
            .map(|part| open_with(&source, &req, &item, part.clone())),
    )
    .await;
    let all = content();
    for (part, opened) in parts.iter().zip(opened) {
        let bytes = collect(opened.unwrap()).await;
        assert_eq!(
            bytes,
            all[usize::try_from(part.start).unwrap()..usize::try_from(part.end).unwrap()]
        );
    }

    let parts_seen: Vec<Entry> = server.seen().split_off(after_probe);
    let mut by_connection: BTreeMap<usize, Vec<Seen>> = BTreeMap::new();
    for entry in &parts_seen {
        by_connection
            .entry(entry.connection)
            .or_default()
            .push(entry.seen.clone());
    }
    let signed: Vec<_> = by_connection
        .values()
        .filter(|seen| seen.contains(&Seen::Negotiate))
        .collect();
    assert_eq!(signed.len(), 4, "four connections signed in");
    for seen in signed {
        assert_eq!(
            *seen,
            [Seen::Negotiate, Seen::Authenticate(true)],
            "step 1 and step 2 once, on the same connection"
        );
    }
    for entry in signed_connections(&server).values().flatten() {
        assert_eq!(entry.header.as_deref(), Some("keep-alive"), "{entry:?}");
        assert_eq!(entry.path, PATH);
    }
    let mut ranges: Vec<_> = parts_seen
        .iter()
        .filter(|entry| matches!(entry.seen, Seen::Authenticate(_)))
        .filter_map(|entry| entry.range.clone())
        .collect();
    ranges.sort();
    assert_eq!(
        ranges,
        [
            "bytes=0-249",
            "bytes=250-499",
            "bytes=500-749",
            "bytes=750-999"
        ]
    );
}

#[tokio::test]
async fn the_messages_of_one_sign_in_use_keep_alive_on_one_connection_ac1() {
    let server = NtlmServer::start().await;
    let source = signing(&Vault::holding(ALICE));
    probed(&source, &with_credential(&server.link())).await;
    let signed = signed_connections(&server);
    assert_eq!(signed.len(), 1);
    let entries = signed.values().next().unwrap();
    assert_eq!(
        entries.len(),
        2,
        "step 1 and step 2; the answer to step 2 is step 3: {entries:?}"
    );
    assert_eq!(entries[0].seen, Seen::Negotiate);
    assert_eq!(entries[1].seen, Seen::Authenticate(true));
    assert!(
        entries
            .iter()
            .all(|e| e.header.as_deref() == Some("keep-alive"))
    );
}

#[tokio::test]
async fn without_a_credential_sign_in_is_required_and_basic_over_http_is_refused_ac1_ac2() {
    let ntlm = NtlmServer::start().await;
    let source = signing(&Vault::holding(ALICE));
    let error = source
        .probe(&request(&ntlm.link()), &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(code(error), "source.sign_in");
    assert!(ntlm.seen().iter().all(|e| e.seen == Seen::Plain));
    assert_eq!(ntlm.seen().len(), 1);

    let basic = NtlmServer::with_mode(Mode::Basic).await;
    let vault = Vault::holding(ALICE);
    let error = signing(&vault)
        .probe(&with_credential(&basic.link()), &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(code(error), "source.basic_refused");
    assert!(basic.seen().iter().all(|e| e.seen == Seen::Plain));
    assert!(
        vault.asked.lock().unwrap().is_empty(),
        "the store is not opened for Basic over HTTP without the rule"
    );
}

#[tokio::test]
async fn a_credential_without_a_store_is_sign_in_ac1() {
    let server = NtlmServer::start().await;
    let error = HttpSource::new()
        .probe(&with_credential(&server.link()), &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(code(error), "source.sign_in");
    assert_eq!(server.negotiates(), 0);
}

#[tokio::test]
async fn a_connection_that_breaks_between_the_steps_is_transient_and_the_next_try_signs_in_ac1() {
    let server = NtlmServer::with_mode(Mode::CloseAfterChallenge).await;
    let source = signing(&Vault::holding(ALICE));
    let req = with_credential(&server.link());
    let error = source.probe(&req, &TcpLane).await.err().unwrap();
    assert!(
        matches!(
            error,
            SourceError::Transient {
                reason: xd_core::source::TransientReason::Interrupted,
                retry_after_secs: None,
            }
        ),
        "{error:?}"
    );
    assert_eq!(server.negotiates(), 1);
    assert_eq!(
        server.authenticates(),
        0,
        "nothing of the proof of the password was sent"
    );

    let item = probed(&source, &req).await;
    assert_eq!(item.size, Some(SIZE));
    assert_eq!(server.negotiates(), 2);
    assert_eq!(server.authenticates(), 1, "step 2, on the new connection");
    assert!(server.connections.load(std::sync::atomic::Ordering::SeqCst) >= 3);
}

#[tokio::test]
async fn a_bad_credential_text_is_source_credential_and_nothing_is_sent_ac1() {
    for text in ["alice", ":Passw0rd!x1", "XDL\\alice:", "XDL\\:pw"] {
        let server = NtlmServer::start().await;
        let source = signing(&Vault::holding(text));
        let error = source
            .probe(&with_credential(&server.link()), &TcpLane)
            .await
            .err()
            .unwrap();
        assert_eq!(code(error), "source.credential", "{text}");
        assert_eq!(server.negotiates() + server.authenticates(), 0, "{text}");
        assert!(server.seen().iter().all(|e| e.seen == Seen::Plain));
    }
}

#[tokio::test]
async fn a_secret_that_cannot_be_opened_is_a_coded_failure_ac1() {
    for (error, wanted) in [
        (SecretError::Locked, "secrets.locked"),
        (SecretError::Missing, "secrets.missing"),
        (SecretError::Denied, "secrets.denied"),
    ] {
        let server = NtlmServer::start().await;
        let source = signing(&Vault::failing(error));
        let got = source
            .probe(&with_credential(&server.link()), &TcpLane)
            .await
            .err()
            .unwrap();
        assert_eq!(code(got), wanted);
        assert!(server.seen().iter().all(|e| e.seen == Seen::Plain));
    }
}

#[tokio::test]
async fn a_wrong_password_is_sent_once_and_never_again_ac2() {
    let server = NtlmServer::start().await;
    let vault = Vault::holding(WRONG_TEXT);
    let source = signing(&vault);
    let req = with_credential(&server.link());
    let error = source.probe(&req, &TcpLane).await.err().unwrap();
    assert_eq!(code(error), "source.sign_in");
    assert_eq!(server.authenticates(), 1);
    let negotiates = server.negotiates();

    let item = Item {
        name: "secret.bin".into(),
        size: Some(SIZE),
        validator: None,
        modified: None,
        content_type: None,
        digests: Vec::new(),
        mirrors: Vec::new(),
    };
    for _ in 0..3 {
        assert_eq!(
            code(source.probe(&req, &TcpLane).await.err().unwrap()),
            "source.sign_in"
        );
        let opened = open_with(&source, &req, &item, 0..10).await;
        assert_eq!(code(opened.err().unwrap()), "source.sign_in");
    }
    assert_eq!(
        server.authenticates(),
        1,
        "the server still saw exactly one step 2"
    );
    assert_eq!(server.negotiates(), negotiates, "no new handshake either");

    vault.set("XDL\\alice:Wr0ngPass!8");
    assert_eq!(
        code(source.probe(&req, &TcpLane).await.err().unwrap()),
        "source.sign_in"
    );
    assert_eq!(server.authenticates(), 2, "a new secret value is a new try");
    vault.set(ALICE);
    assert_eq!(probed(&source, &req).await.size, Some(SIZE));
}

#[tokio::test]
async fn the_refusal_is_kept_per_origin_and_per_source_ac2() {
    let (first, second) = (NtlmServer::start().await, NtlmServer::start().await);
    let source = signing(&Vault::holding(WRONG_TEXT));
    for server in [&first, &second] {
        let req = with_credential(&server.link());
        source.probe(&req, &TcpLane).await.err().unwrap();
        source.probe(&req, &TcpLane).await.err().unwrap();
        assert_eq!(server.authenticates(), 1);
    }
    let fresh = signing(&Vault::holding(WRONG_TEXT));
    fresh
        .probe(&with_credential(&first.link()), &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(
        first.authenticates(),
        2,
        "another source has its own memory"
    );
}

#[tokio::test]
async fn neither_password_is_logged_or_shown_ac3() {
    let server = NtlmServer::start().await;
    let vault = Vault::holding(WRONG_TEXT);
    let source = signing(&vault);
    let req = with_credential(&server.link());
    let mut shown = Vec::new();
    let failed = source.probe(&req, &TcpLane).await.err().unwrap();
    shown.push(format!("{failed:?}"));
    shown.push(format!(
        "{:?}",
        code(source.probe(&req, &TcpLane).await.err().unwrap())
    ));
    vault.set(ALICE);
    let item = probed(&signing(&vault), &req).await;
    assert_eq!(item.size, Some(SIZE));
    shown.push(format!("{req:?}"));
    shown.push(format!("{:?}", Secret(PASSWORD.to_owned())));
    shown.push(format!("{:?}", server.seen()));
    assert_eq!(
        req.headers,
        Vec::<(String, String)>::new(),
        "Authorization is never kept in the request"
    );
    for text in &shown {
        for secret in [PASSWORD, WRONG] {
            assert!(!text.contains(secret), "{secret} shown in {text}");
        }
    }
    let debug = format!("{:?}", signing(&vault));
    assert!(!debug.contains(PASSWORD) && !debug.contains(WRONG));
    let sent: Vec<String> = server
        .seen()
        .iter()
        .map(|e| format!("{:?}", e.seen))
        .collect();
    assert!(sent.iter().all(|line| !line.contains(PASSWORD)));
}

#[tokio::test]
async fn another_origin_after_a_redirect_gets_no_authorization_ac3() {
    let other = NtlmServer::start().await;
    let first = FakeServer::start(1).await;
    first.script("/go", vec![Act::Redirect(other.link())]);
    let vault = Vault::holding(ALICE);
    let req = with_credential(&format!("{}/go", first.url));
    let error = signing(&vault).probe(&req, &TcpLane).await.err().unwrap();
    assert_eq!(code(error), "source.sign_in");
    assert!(other.seen().iter().all(|e| e.seen == Seen::Plain));
    assert_eq!(other.seen().len(), 1, "B was asked once, without a header");
    assert!(vault.asked.lock().unwrap().is_empty());
    for request in first.requests.lock().unwrap().iter() {
        assert!(
            !request
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        );
    }
}

#[tokio::test]
async fn a_redirect_inside_the_origin_still_signs_in_ac1() {
    let server = NtlmServer::start().await;
    let req = with_credential(&format!("{}/start", server.url));
    let item = probed(&signing(&Vault::holding(ALICE)), &req).await;
    assert_eq!(item.size, Some(SIZE));
    assert_eq!(server.negotiates(), 1);
}

#[tokio::test]
async fn a_challenge_that_is_no_challenge_is_sign_in_and_is_not_remembered_ac2() {
    let server = NtlmServer::with_mode(Mode::NoChallenge).await;
    let source = signing(&Vault::holding(ALICE));
    let req = with_credential(&server.link());
    for tries in 1..=2 {
        assert_eq!(
            code(source.probe(&req, &TcpLane).await.err().unwrap()),
            "source.sign_in"
        );
        assert_eq!(
            server.negotiates(),
            tries,
            "no proof was sent, so nothing is remembered"
        );
    }
    assert_eq!(server.authenticates(), 0);
}

#[tokio::test]
async fn a_challenge_that_is_not_base64_is_a_bad_response() {
    let server = NtlmServer::with_mode(Mode::GarbageChallenge).await;
    let error = signing(&Vault::holding(ALICE))
        .probe(&with_credential(&server.link()), &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(code(error), "source.bad_response");
    assert_eq!(server.authenticates(), 0);
}

#[tokio::test]
async fn a_server_that_lets_the_connection_in_at_step_1_gives_the_file() {
    let server = NtlmServer::with_mode(Mode::OpenAfterNegotiate).await;
    let item = probed(
        &signing(&Vault::holding(ALICE)),
        &with_credential(&server.link()),
    )
    .await;
    assert_eq!(item.size, Some(SIZE));
    assert_eq!(server.authenticates(), 0);
}

#[tokio::test]
async fn a_wrong_account_name_is_refused_by_the_real_check_of_the_proof() {
    let server = NtlmServer::accepting(Mode::Ntlm, "bob", PASSWORD).await;
    let source = signing(&Vault::holding(ALICE));
    let error = source
        .probe(&with_credential(&server.link()), &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(code(error), "source.sign_in");
    assert!(
        server
            .seen()
            .iter()
            .any(|e| e.seen == Seen::Authenticate(false))
    );
}

#[tokio::test]
async fn a_secret_without_a_domain_is_refused_by_a_server_that_checks_the_domain() {
    let server = NtlmServer::start().await;
    let source = signing(&Vault::holding("alice:Passw0rd!x1"));
    let error = source
        .probe(&with_credential(&server.link()), &TcpLane)
        .await
        .err()
        .unwrap();
    assert_eq!(code(error), "source.sign_in");
    assert_eq!(server.authenticates(), 1);
}
