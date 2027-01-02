//! Kerberos sign-in (XDWL-202): a KDC and a web server that really speak Kerberos, in the test
//! code. Every request signs in on its own; the password is sent to the KDC once and never again
//! after a refusal.
use crate::{
    common::{TcpLane, collect, only_item, request},
    kerberos_fixture::{Domain, Entry, HOST, Mode, PATH, Web},
    kerberos_kdc::{Fault, Kdc, PASSWORD, Step},
    ntlm::{Vault, code},
    ntlm_server::{self, NtlmServer, SIZE, content},
};
use futures_util::future::join_all;
use serde_json::json;
use std::{ops::Range, sync::Arc};
use xd_core::{
    control::{SecretError, Secrets},
    source::{Item, Opened, Request, Source, SourceError, Transfer},
};
use xd_source_http::HttpSource;

const ALICE: &str = "alice:Passw0rd!x1";
const WRONG_TEXT: &str = "alice:Wr0ngPass!9";
const DC: &str = "dc.xdl.test";

struct World {
    kdc: Kdc,
    web: Web,
    lane: Domain,
    vault: Arc<Vault>,
    source: HttpSource,
}

impl World {
    async fn start(mode: Mode) -> Self {
        Self::with_secret(mode, ALICE).await
    }

    async fn with_secret(mode: Mode, secret: &str) -> Self {
        let kdc = Kdc::start(PASSWORD).await;
        let web = Web::start(mode, &kdc).await;
        let lane = Domain::new(&[(DC, kdc.port), (HOST, web.port)]);
        let vault = Vault::holding(secret);
        let source = HttpSource::new().with_secrets(Arc::clone(&vault) as Arc<dyn Secrets>);
        Self {
            kdc,
            web,
            lane,
            vault,
            source,
        }
    }

    fn request(&self) -> Request {
        let mut req = request(&format!("http://{HOST}{PATH}"));
        req.credential = Some("site/xdl".to_owned());
        req.options.insert(
            "kerberos".to_owned(),
            json!({"realm": "XDL.TEST", "kdc": format!("tcp://{DC}:88")}),
        );
        req
    }

    async fn probe(&self, req: &Request) -> Result<Item, SourceError> {
        let probe = self.source.probe(req, &self.lane).await?;
        Ok(only_item(probe))
    }

    async fn open(
        &self,
        req: &Request,
        item: &Item,
        range: Range<u64>,
    ) -> Result<Opened, SourceError> {
        let Transfer::Ranged(ranged) = self.source.transfer() else {
            panic!("the http source is ranged");
        };
        ranged.open(req, item, range, &self.lane).await
    }
}

fn item() -> Item {
    Item {
        name: "secret.bin".into(),
        size: Some(SIZE),
        validator: None,
        modified: None,
        content_type: None,
        digests: Vec::new(),
        mirrors: Vec::new(),
    }
}

fn part(range: &Range<u64>) -> Vec<u8> {
    content()[usize::try_from(range.start).unwrap()..usize::try_from(range.end).unwrap()].to_vec()
}

#[tokio::test]
async fn every_request_gets_its_own_ticket_and_the_file_is_right_ac1() {
    let world = World::start(Mode::Negotiate).await;
    let req = world.request();
    let found = world.probe(&req).await.unwrap();
    assert_eq!(found.size, Some(SIZE));
    let parts = [0..250, 250..500, 500..750, 750..1000];
    let opened = join_all(
        parts
            .iter()
            .map(|range| world.open(&req, &found, range.clone())),
    )
    .await;
    for (range, opened) in parts.iter().zip(opened) {
        assert_eq!(collect(opened.unwrap()).await, part(range));
    }
    assert_eq!(
        world.kdc.tickets(),
        5,
        "one ticket for the probe and one for each part"
    );
    let signed: Vec<Entry> = world.web.authorized();
    assert_eq!(signed.len(), 5);
    for entry in &signed {
        assert_eq!(entry.principal.as_deref(), Some("alice@XDL.TEST"));
    }
    let mut ranges: Vec<_> = signed
        .iter()
        .filter_map(|entry| entry.range.clone())
        .collect();
    ranges.sort();
    assert_eq!(
        ranges,
        [
            "bytes=0-0",
            "bytes=0-249",
            "bytes=250-499",
            "bytes=500-749",
            "bytes=750-999"
        ]
    );
    assert_eq!(world.kdc.connections(), world.lane.connections_to(DC));
    assert_eq!(
        world.kdc.connections(),
        5 * 3,
        "AS without and with proof, and TGS, per request"
    );
    assert_eq!(world.kdc.failed_preauth(), 0);
}

fn is_transient(error: &SourceError) -> bool {
    matches!(
        error,
        SourceError::Transient {
            reason: xd_core::source::TransientReason::Interrupted,
            retry_after_secs: None,
        }
    )
}

/// What the KDC and the server have seen since `(kdc, authorized)` were counted.
fn quiet_since(world: &World, (kdc, authorized): (usize, usize)) {
    assert_eq!(world.kdc.connections(), kdc, "the KDC saw a new connection");
    assert_eq!(
        world.web.authorized().len(),
        authorized,
        "the server saw a new ticket"
    );
}

fn counts(world: &World) -> (usize, usize) {
    (world.kdc.connections(), world.web.authorized().len())
}

#[tokio::test]
async fn kerberos_runs_when_the_server_offers_ntlm_too_and_ntlm_runs_without_settings_ac1() {
    let world = World::start(Mode::Both).await;
    let found = world.probe(&world.request()).await.unwrap();
    assert_eq!(found.size, Some(SIZE));
    assert!(
        world.web.seen().iter().all(|entry| !entry
            .authorization
            .as_deref()
            .unwrap_or_default()
            .starts_with("NTLM")),
        "the server saw no NTLM message"
    );

    let server = NtlmServer::with_mode(ntlm_server::Mode::WithNegotiate).await;
    let mut req = request(&server.link());
    req.credential = Some("site/xdl".to_owned());
    let source = HttpSource::new()
        .with_secrets(Vault::holding("XDL\\alice:Passw0rd!x1") as Arc<dyn Secrets>);
    let item = only_item(source.probe(&req, &TcpLane).await.unwrap());
    assert_eq!(item.size, Some(SIZE));
    assert_eq!((server.negotiates(), server.authenticates()), (1, 1));
}

#[tokio::test]
async fn without_a_credential_or_settings_is_sign_in_and_basic_over_http_is_refused_ac1_ac2() {
    let world = World::start(Mode::Negotiate).await;
    let mut no_credential = world.request();
    no_credential.credential = None;
    let mut no_settings = world.request();
    no_settings.options.clear();
    for req in [no_credential, no_settings] {
        assert_eq!(
            code(world.probe(&req).await.err().unwrap()),
            "source.sign_in"
        );
    }
    assert_eq!(world.kdc.connections(), 0);
    assert!(world.web.authorized().is_empty());

    let basic = World::start(Mode::Basic).await;
    assert_eq!(
        code(basic.probe(&basic.request()).await.err().unwrap()),
        "source.basic_refused"
    );
    assert_eq!(basic.kdc.connections(), 0);
    assert!(basic.web.authorized().is_empty());
    assert!(
        basic.vault.asked().is_empty(),
        "the store is not opened for Basic over HTTP without the rule"
    );
}

#[tokio::test]
async fn a_credential_without_a_store_is_sign_in_and_the_kdc_is_not_asked_ac1() {
    let world = World::start(Mode::Negotiate).await;
    let error = HttpSource::new()
        .probe(&world.request(), &world.lane)
        .await
        .err()
        .unwrap();
    assert_eq!(code(error), "source.sign_in");
    assert_eq!(world.kdc.connections(), 0);
}

#[tokio::test]
async fn an_answer_without_the_final_token_or_with_a_wrong_one_is_bad_response_ac1() {
    for mode in [Mode::NoFinalToken, Mode::WrongFinalToken] {
        let world = World::start(mode).await;
        let error = world.probe(&world.request()).await.err().unwrap();
        assert_eq!(code(error), "source.bad_response", "{mode:?}");
        assert_eq!(
            world.kdc.connections(),
            3,
            "{mode:?}: the KDC is not asked again"
        );
        assert_eq!(world.web.authorized().len(), 1, "{mode:?}");
    }
}

#[tokio::test]
async fn a_kdc_that_closes_is_transient_and_the_next_try_signs_in_ac1() {
    let world = World::start(Mode::Negotiate).await;
    world.kdc.set_fault(Fault::CloseFirst);
    let req = world.request();
    let error = world.probe(&req).await.err().unwrap();
    assert!(is_transient(&error), "{error:?}");
    assert_eq!(world.kdc.connections(), 1);
    assert!(world.web.authorized().is_empty());
    assert_eq!(world.probe(&req).await.unwrap().size, Some(SIZE));
    assert_eq!(world.kdc.failed_preauth(), 0);
}

#[tokio::test]
async fn a_kdc_that_cannot_be_reached_is_transient_ac1() {
    let world = World::start(Mode::Negotiate).await;
    let lane = Domain::new(&[(HOST, world.web.port)]);
    let error = world
        .source
        .probe(&world.request(), &lane)
        .await
        .err()
        .unwrap();
    assert!(is_transient(&error), "{error:?}");
    assert_eq!(lane.connections_to(DC), 1);
    assert!(world.web.authorized().is_empty());
}

#[tokio::test]
async fn bad_settings_or_credential_text_is_source_credential_and_nothing_is_sent_ac1() {
    let bad_settings = [
        json!("tcp://dc"),
        json!({"realm": "", "kdc": "tcp://dc.xdl.test:88"}),
        json!({"realm": "XDL.TEST", "kdc": "udp://dc.xdl.test:88"}),
        json!({"realm": "XDL.TEST"}),
    ];
    for value in bad_settings {
        let world = World::start(Mode::Negotiate).await;
        let mut req = world.request();
        req.options.insert("kerberos".to_owned(), value.clone());
        assert_eq!(
            code(world.probe(&req).await.err().unwrap()),
            "source.credential",
            "{value}"
        );
        assert_eq!(world.kdc.connections(), 0);
        assert!(world.web.authorized().is_empty());
    }
    for text in ["alice", ":Passw0rd!x1", "alice:", "XDL\\:pw", "a\\b\\c:pw"] {
        let world = World::with_secret(Mode::Negotiate, text).await;
        let error = world.probe(&world.request()).await.err().unwrap();
        assert_eq!(code(error), "source.credential", "{text}");
        assert_eq!(world.kdc.connections(), 0, "{text}");
        assert!(world.web.authorized().is_empty(), "{text}");
    }
}

#[tokio::test]
async fn a_secret_that_cannot_be_opened_is_a_coded_failure_ac1() {
    for (error, wanted) in [
        (SecretError::Locked, "secrets.locked"),
        (SecretError::Missing, "secrets.missing"),
        (SecretError::Denied, "secrets.denied"),
    ] {
        let world = World::start(Mode::Negotiate).await;
        let source = HttpSource::new().with_secrets(Vault::failing(error) as Arc<dyn Secrets>);
        let got = source
            .probe(&world.request(), &world.lane)
            .await
            .err()
            .unwrap();
        assert_eq!(code(got), wanted);
        assert_eq!(world.kdc.connections(), 0);
        assert!(world.web.authorized().is_empty());
    }
}

#[tokio::test]
async fn a_domain_part_of_the_account_is_not_used_ac1() {
    let world = World::with_secret(Mode::Negotiate, "XDL\\alice:Passw0rd!x1").await;
    assert_eq!(
        world.probe(&world.request()).await.unwrap().size,
        Some(SIZE)
    );
    assert_eq!(
        world.web.authorized()[0].principal.as_deref(),
        Some("alice@XDL.TEST")
    );
}

#[tokio::test]
async fn a_wrong_password_is_sent_once_and_never_again_ac2() {
    let world = World::with_secret(Mode::Negotiate, WRONG_TEXT).await;
    let req = world.request();
    assert_eq!(
        code(world.probe(&req).await.err().unwrap()),
        "source.sign_in"
    );
    assert_eq!(world.kdc.failed_preauth(), 1);
    let messages = world.kdc.messages();
    assert_eq!(
        messages
            .iter()
            .map(|m| (m.step, m.preauth))
            .collect::<Vec<_>>(),
        [(Step::As, false), (Step::As, true)]
    );
    let before = counts(&world);
    for _ in 0..3 {
        assert_eq!(
            code(world.probe(&req).await.err().unwrap()),
            "source.sign_in"
        );
        let opened = world.open(&req, &item(), 0..10).await;
        assert_eq!(code(opened.err().unwrap()), "source.sign_in");
    }
    assert_eq!(
        world.kdc.failed_preauth(),
        1,
        "one failed pre-authentication in all"
    );
    quiet_since(&world, before);

    world.vault.set("alice:Wr0ngPass!8");
    assert_eq!(
        code(world.probe(&req).await.err().unwrap()),
        "source.sign_in"
    );
    assert_eq!(world.kdc.failed_preauth(), 2, "a new secret is a new try");
    let mut other = req.clone();
    other.options.insert(
        "kerberos".to_owned(),
        json!({"realm": "XDL.TEST", "kdc": format!("tcp://{DC}:89")}),
    );
    assert_eq!(
        code(world.probe(&other).await.err().unwrap()),
        "source.sign_in"
    );
    assert_eq!(
        world.kdc.failed_preauth(),
        3,
        "other settings are a new try"
    );
    world.vault.set(ALICE);
    assert_eq!(world.probe(&req).await.unwrap().size, Some(SIZE));
}

#[tokio::test]
async fn an_error_of_the_kdc_is_sign_in_and_is_not_tried_again_ac2() {
    let faults = [
        ("expired ticket", Fault::Error(Step::Tgs, 32)),
        ("clock skew", Fault::Error(Step::Tgs, 37)),
        ("disabled account", Fault::Error(Step::As, 18)),
        ("unknown service", Fault::Error(Step::Tgs, 7)),
    ];
    for (what, fault) in faults {
        let world = World::start(Mode::Negotiate).await;
        world.kdc.set_fault(fault);
        let req = world.request();
        assert_eq!(
            code(world.probe(&req).await.err().unwrap()),
            "source.sign_in",
            "{what}"
        );
        assert!(world.kdc.connections() > 0, "{what}");
        assert!(world.web.authorized().is_empty(), "{what}");
        let before = counts(&world);
        assert_eq!(
            code(world.probe(&req).await.err().unwrap()),
            "source.sign_in",
            "{what}"
        );
        quiet_since(&world, before);
    }
}

#[tokio::test]
async fn a_name_without_a_service_principal_is_sign_in_ac2() {
    let world = World::start(Mode::Negotiate).await;
    let lane = Domain::new(&[(DC, world.kdc.port), ("nospn.xdl.test", world.web.port)]);
    let mut req = world.request();
    req.link = format!("http://nospn.xdl.test{PATH}");
    let error = world.source.probe(&req, &lane).await.err().unwrap();
    assert_eq!(code(error), "source.sign_in");
    assert!(world.web.authorized().is_empty());
}

#[tokio::test]
async fn a_server_that_refuses_the_ticket_is_sign_in_and_not_tried_again_ac2() {
    let world = World::start(Mode::RefuseTicket).await;
    let req = world.request();
    assert_eq!(
        code(world.probe(&req).await.err().unwrap()),
        "source.sign_in"
    );
    assert_eq!(world.web.authorized().len(), 1);
    let before = counts(&world);
    assert_eq!(
        code(world.probe(&req).await.err().unwrap()),
        "source.sign_in"
    );
    quiet_since(&world, before);

    // The refusal of Kerberos does not hide the NTLM sign-in of the same origin and secret.
    let mut ntlm = req.clone();
    ntlm.options.clear();
    assert_eq!(
        code(world.probe(&ntlm).await.err().unwrap()),
        "source.sign_in"
    );
    let last = world.web.seen().pop().unwrap();
    assert!(
        last.authorization.unwrap_or_default().starts_with("NTLM"),
        "NTLM was tried"
    );
}

#[tokio::test]
async fn the_password_is_nowhere_but_in_the_proof_for_the_kdc_ac3() {
    let good = World::start(Mode::Negotiate).await;
    let req = good.request();
    assert_eq!(good.probe(&req).await.unwrap().size, Some(SIZE));
    let bad = World::with_secret(Mode::Negotiate, WRONG_TEXT).await;
    let failure = bad.probe(&bad.request()).await.err().unwrap();
    let shown = [
        format!("{failure:?}"),
        format!("{req:?}"),
        format!("{:?}", good.source),
        format!("{:?}", bad.source),
    ];
    for text in shown {
        assert!(
            !text.contains("Passw0rd") && !text.contains("Wr0ngPass"),
            "{text}"
        );
    }
    assert!(
        req.headers
            .iter()
            .all(|(name, _)| !name.eq_ignore_ascii_case("authorization"))
    );
    for world in [&good, &bad] {
        for message in world.kdc.messages() {
            for password in ["Passw0rd!x1", "Wr0ngPass!9"] {
                assert!(
                    !message
                        .bytes
                        .windows(password.len())
                        .any(|w| w == password.as_bytes()),
                    "the password is in clear for the KDC"
                );
            }
        }
    }
}

#[tokio::test]
async fn after_a_redirect_to_another_origin_no_ticket_is_sent_ac3() {
    let kdc = Kdc::start(PASSWORD).await;
    let second = Web::start(Mode::Negotiate, &kdc).await;
    let first = Web::start(Mode::Redirect("http://other.xdl.test/krb/secret.bin"), &kdc).await;
    let lane = Domain::new(&[
        (DC, kdc.port),
        (HOST, first.port),
        ("other.xdl.test", second.port),
    ]);
    let world = World::start(Mode::Negotiate).await;
    let error = world
        .source
        .probe(&world.request(), &lane)
        .await
        .err()
        .unwrap();
    assert_eq!(code(error), "source.sign_in");
    assert_eq!(second.seen().len(), 1);
    assert!(second.authorized().is_empty());
    assert_eq!(kdc.connections(), 0);
    assert_eq!(lane.connections_to(DC), 0);
}
