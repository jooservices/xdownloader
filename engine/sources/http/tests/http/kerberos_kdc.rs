//! A KDC that speaks Kerberos: the AS exchange with pre-authentication and the TGS exchange, with
//! AES256 keys derived from the password, tickets that the server can decrypt and errors of the
//! KDC. Its replies follow RFC 4120 and the mock in the tests of `sspi` 0.24.0 (MIT OR Apache-2.0),
//! which was its model.
use picky_asn1::{
    date::GeneralizedTime,
    restricted_string::IA5String,
    wrapper::{
        Asn1SequenceOf, ExplicitContextTag0, ExplicitContextTag1, ExplicitContextTag2,
        ExplicitContextTag3, ExplicitContextTag4, ExplicitContextTag5, ExplicitContextTag6,
        ExplicitContextTag7, ExplicitContextTag9, ExplicitContextTag10, ExplicitContextTag12,
        IntegerAsn1, OctetStringAsn1, Optional,
    },
};
use picky_krb::{
    constants::{
        error_codes::{
            KDC_ERR_PREAUTH_FAILED, KDC_ERR_PREAUTH_REQUIRED, KDC_ERR_S_PRINCIPAL_UNKNOWN,
        },
        etypes::AES256_CTS_HMAC_SHA1_96,
        key_usages::{
            AS_REP_ENC, TGS_REP_ENC_SESSION_KEY, TGS_REQ_PA_DATA_AP_REQ_AUTHENTICATOR, TICKET_REP,
        },
        types::{
            AS_REP_MSG_TYPE, KRB_ERROR_MSG_TYPE, PA_ENC_TIMESTAMP, PA_ENC_TIMESTAMP_KEY_USAGE,
            PA_ETYPE_INFO2_TYPE, PA_TGS_REQ_TYPE, TGS_REP_MSG_TYPE,
        },
    },
    crypto::CipherSuite,
    data_types::{
        Authenticator, EncTicketPart, EncTicketPartInner, EncryptedData, EncryptionKey,
        EtypeInfo2Entry, KerberosFlags, KerberosStringAsn1, KerberosTime, LastReq, LastReqInner,
        Microseconds, PaData, PaEncTsEnc, PrincipalName, Realm, Ticket, TicketInner,
        TransitedEncoding,
    },
    messages::{
        ApReq, AsRep, AsReq, EncAsRepPart, EncKdcRepPart, EncTgsRepPart, KdcRep, KdcReq, KrbError,
        KrbErrorInner, TgsRep, TgsReq,
    },
};
use sspi::KERBEROS_VERSION;
use std::{
    collections::hash_map::RandomState,
    hash::BuildHasher,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use time::{Duration, OffsetDateTime};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

pub const REALM: &str = "XDL.TEST";
pub const USER: &str = "alice";
pub const PASSWORD: &str = "Passw0rd!x1";
pub const SERVICE: [&str; 2] = ["HTTP", "web.xdl.test"];
const AES256: u8 = AES256_CTS_HMAC_SHA1_96 as u8;
const SKEW: Duration = Duration::seconds(300);

/// Which exchange a message belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    As,
    Tgs,
}

/// What the KDC does wrong on purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    None,
    /// Every message of this exchange is answered with this error of Kerberos.
    Error(Step, u32),
    /// The first connection is closed before an answer.
    CloseFirst,
}

/// One message the KDC has received.
#[derive(Clone, Debug)]
pub struct Message {
    pub step: Step,
    /// The AS-REQ held a pre-authentication timestamp.
    pub preauth: bool,
    pub bytes: Vec<u8>,
}

pub struct Kdc {
    pub port: u16,
    state: Arc<State>,
}

struct State {
    password: Mutex<String>,
    fault: Mutex<Fault>,
    tgt_key: Vec<u8>,
    service_key: Vec<u8>,
    connections: AtomicUsize,
    messages: Mutex<Vec<Message>>,
    failed_preauth: AtomicUsize,
    tickets: AtomicUsize,
    close_once: AtomicBool,
}

/// `len` bytes that nobody can guess: a hash of a counter with the random key of the process.
fn random_bytes(len: usize) -> Vec<u8> {
    static STATE: std::sync::OnceLock<RandomState> = std::sync::OnceLock::new();
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let state = STATE.get_or_init(RandomState::new);
    let mut bytes = Vec::new();
    while bytes.len() < len {
        let next = state.hash_one(COUNTER.fetch_add(1, Ordering::SeqCst));
        bytes.extend_from_slice(&next.to_le_bytes());
    }
    bytes.truncate(len);
    bytes
}

pub fn principal(kind: u8, parts: &[&str]) -> PrincipalName {
    PrincipalName {
        name_type: ExplicitContextTag0::from(IntegerAsn1::from(vec![kind])),
        name_string: ExplicitContextTag1::from(Asn1SequenceOf::from(
            parts
                .iter()
                .map(|part| {
                    KerberosStringAsn1::from(IA5String::from_string((*part).to_owned()).unwrap())
                })
                .collect::<Vec<_>>(),
        )),
    }
}

fn names(name: &PrincipalName) -> Vec<String> {
    name.name_string
        .0
        .0
        .iter()
        .map(|part| part.to_string())
        .collect()
}

fn time_of(at: OffsetDateTime) -> KerberosTime {
    KerberosTime::from(GeneralizedTime::from(at))
}

fn integer(value: u8) -> IntegerAsn1 {
    IntegerAsn1::from(vec![value])
}

/// The long-term key of an account: AES256, with the salt of MIT and Samba (realm and name).
fn user_key(password: &str) -> Vec<u8> {
    CipherSuite::Aes256CtsHmacSha196
        .cipher()
        .generate_key_from_password(password.as_bytes(), format!("{REALM}{USER}").as_bytes())
        .unwrap()
}

impl Kdc {
    /// The key of the service `HTTP/web.xdl.test`, for the server that decrypts the tickets.
    pub fn service_key(&self) -> Vec<u8> {
        self.state.service_key.clone()
    }

    pub async fn start(password: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(State {
            password: Mutex::new(password.to_owned()),
            fault: Mutex::new(Fault::None),
            tgt_key: random_bytes(32),
            service_key: random_bytes(32),
            connections: AtomicUsize::new(0),
            messages: Mutex::new(Vec::new()),
            failed_preauth: AtomicUsize::new(0),
            tickets: AtomicUsize::new(0),
            close_once: AtomicBool::new(false),
        });
        let shared = Arc::clone(&state);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let state = Arc::clone(&shared);
                tokio::spawn(async move {
                    state.connections.fetch_add(1, Ordering::SeqCst);
                    let mut length = [0_u8; 4];
                    if stream.read_exact(&mut length).await.is_err() {
                        return;
                    }
                    let mut body = vec![0_u8; u32::from_be_bytes(length) as usize];
                    if stream.read_exact(&mut body).await.is_err() {
                        return;
                    }
                    if state.close_once.swap(false, Ordering::SeqCst) {
                        return;
                    }
                    let reply = state.answer(&body);
                    let mut framed = u32::try_from(reply.len()).unwrap().to_be_bytes().to_vec();
                    framed.extend_from_slice(&reply);
                    let _ = stream.write_all(&framed).await;
                });
            }
        });
        Self { port, state }
    }

    pub fn set_fault(&self, fault: Fault) {
        *self.state.fault.lock().unwrap() = fault;
        self.state
            .close_once
            .store(fault == Fault::CloseFirst, Ordering::SeqCst);
    }

    pub fn connections(&self) -> usize {
        self.state.connections.load(Ordering::SeqCst)
    }

    pub fn messages(&self) -> Vec<Message> {
        self.state.messages.lock().unwrap().clone()
    }

    /// How many pre-authentications had a timestamp that the password did not decrypt.
    pub fn failed_preauth(&self) -> usize {
        self.state.failed_preauth.load(Ordering::SeqCst)
    }

    /// How many service tickets were given.
    pub fn tickets(&self) -> usize {
        self.state.tickets.load(Ordering::SeqCst)
    }
}

impl State {
    fn answer(&self, body: &[u8]) -> Vec<u8> {
        let answer = if let Ok(request) = picky_asn1_der::from_bytes::<AsReq>(body) {
            let preauth = request.0.padata.0.as_ref().is_some_and(has_timestamp);
            self.record(Step::As, preauth, body);
            self.as_exchange(request)
                .map(|reply| picky_asn1_der::to_vec(&reply).unwrap())
        } else {
            let request: TgsReq = picky_asn1_der::from_bytes(body).expect("an AS-REQ or a TGS-REQ");
            self.record(Step::Tgs, false, body);
            self.tgs_exchange(request)
                .map(|reply| picky_asn1_der::to_vec(&reply).unwrap())
        };
        answer.unwrap_or_else(|error| picky_asn1_der::to_vec(&*error).unwrap())
    }

    fn record(&self, step: Step, preauth: bool, bytes: &[u8]) {
        self.messages.lock().unwrap().push(Message {
            step,
            preauth,
            bytes: bytes.to_vec(),
        });
    }

    fn fault_for(&self, step: Step) -> Option<u32> {
        match *self.fault.lock().unwrap() {
            Fault::Error(at, code) if at == step => Some(code),
            _ => None,
        }
    }

    fn error(&self, code: u32, sname: PrincipalName, salt: bool) -> Box<KrbError> {
        let now = OffsetDateTime::now_utc();
        let padata = if salt {
            vec![etype_info2(), timestamp_method()]
        } else {
            Vec::new()
        };
        Box::new(KrbError::from(KrbErrorInner {
            pvno: ExplicitContextTag0::from(IntegerAsn1(vec![KERBEROS_VERSION])),
            msg_type: ExplicitContextTag1::from(integer(KRB_ERROR_MSG_TYPE)),
            ctime: Optional::from(None),
            cusec: Optional::from(None),
            stime: ExplicitContextTag4::from(time_of(now)),
            susec: ExplicitContextTag5::from(Microseconds::from(
                now.microsecond().min(999_999).to_be_bytes().to_vec(),
            )),
            error_code: ExplicitContextTag6::from(code),
            crealm: Optional::from(None),
            cname: Optional::from(None),
            realm: ExplicitContextTag9::from(realm()),
            sname: ExplicitContextTag10::from(sname),
            e_text: Optional::from(None),
            e_data: Optional::from((!padata.is_empty()).then(|| {
                ExplicitContextTag12::from(OctetStringAsn1::from(
                    picky_asn1_der::to_vec(&Asn1SequenceOf::from(padata)).unwrap(),
                ))
            })),
        }))
    }

    fn as_exchange(&self, request: AsReq) -> Result<AsRep, Box<KrbError>> {
        let KdcReq {
            padata, req_body, ..
        } = request.0;
        let body = req_body.0;
        let tgs = principal(2, &["krbtgt", REALM]);
        if let Some(code) = self.fault_for(Step::As) {
            return Err(self.error(code, tgs, false));
        }
        // The client names itself `alice@XDL.TEST` (an enterprise name); the KDC answers with the
        // account: `alice`.
        let asked = names(&body.cname.0.expect("a client name").0).join("/");
        let account = asked.split('@').next().unwrap_or_default();
        let cname = principal(1, &[account]);
        let password = self.password.lock().unwrap().clone();
        let key = user_key(&password);
        let stamp = padata
            .0
            .and_then(|list| {
                list.0
                    .0
                    .into_iter()
                    .find(|item| item.padata_type.0.0 == PA_ENC_TIMESTAMP)
            })
            .ok_or_else(|| self.error(KDC_ERR_PREAUTH_REQUIRED, tgs.clone(), true))?;
        if !self.timestamp_is_right(&stamp, &key) {
            self.failed_preauth.fetch_add(1, Ordering::SeqCst);
            return Err(self.error(KDC_ERR_PREAUTH_FAILED, tgs, true));
        }
        let session = random_bytes(32);
        let part = enc_part(
            &session,
            body.nonce.0,
            body.kdc_options.0.clone(),
            tgs.clone(),
        );
        let cipher = CipherSuite::Aes256CtsHmacSha196.cipher();
        let sealed = cipher
            .encrypt(
                &key,
                AS_REP_ENC,
                &picky_asn1_der::to_vec(&EncAsRepPart::from(part)).unwrap(),
            )
            .unwrap();
        Ok(AsRep::from(KdcRep {
            pvno: ExplicitContextTag0::from(IntegerAsn1(vec![KERBEROS_VERSION])),
            msg_type: ExplicitContextTag1::from(integer(AS_REP_MSG_TYPE)),
            padata: Optional::from(Some(ExplicitContextTag2::from(Asn1SequenceOf::from(vec![
                etype_info2(),
            ])))),
            crealm: ExplicitContextTag3::from(realm()),
            cname: ExplicitContextTag4::from(cname.clone()),
            ticket: ExplicitContextTag5::from(ticket(
                &tgs,
                &self.tgt_key,
                &session,
                &cname,
                body.kdc_options.0,
            )),
            enc_part: ExplicitContextTag6::from(encrypted(sealed)),
        }))
    }

    fn timestamp_is_right(&self, stamp: &PaData, key: &[u8]) -> bool {
        let Ok(sealed) = picky_asn1_der::from_bytes::<EncryptedData>(&stamp.padata_data.0.0) else {
            return false;
        };
        let cipher = CipherSuite::Aes256CtsHmacSha196.cipher();
        let Ok(plain) = cipher.decrypt(key, PA_ENC_TIMESTAMP_KEY_USAGE, &sealed.cipher.0.0) else {
            return false;
        };
        let Ok(stamp) = picky_asn1_der::from_bytes::<PaEncTsEnc>(&plain) else {
            return false;
        };
        OffsetDateTime::try_from(stamp.patimestamp.0.0)
            .is_ok_and(|at| (at - OffsetDateTime::now_utc()).abs() < SKEW)
    }

    fn tgs_exchange(&self, request: TgsReq) -> Result<TgsRep, Box<KrbError>> {
        let KdcReq {
            padata, req_body, ..
        } = request.0;
        let body = req_body.0;
        let sname = body.sname.0.expect("a service name").0;
        if let Some(code) = self.fault_for(Step::Tgs) {
            return Err(self.error(code, sname, false));
        }
        if names(&sname) != SERVICE {
            return Err(self.error(KDC_ERR_S_PRINCIPAL_UNKNOWN, sname, false));
        }
        let (tgt_session, cname) = self.open_tgt(&padata.0.expect("pre-authentication").0);
        let session = random_bytes(32);
        let part = enc_part(
            &session,
            body.nonce.0,
            body.kdc_options.0.clone(),
            sname.clone(),
        );
        let sealed = CipherSuite::Aes256CtsHmacSha196
            .cipher()
            .encrypt(
                &tgt_session,
                TGS_REP_ENC_SESSION_KEY,
                &picky_asn1_der::to_vec(&EncTgsRepPart::from(part)).unwrap(),
            )
            .unwrap();
        self.tickets.fetch_add(1, Ordering::SeqCst);
        Ok(TgsRep::from(KdcRep {
            pvno: ExplicitContextTag0::from(IntegerAsn1(vec![KERBEROS_VERSION])),
            msg_type: ExplicitContextTag1::from(integer(TGS_REP_MSG_TYPE)),
            padata: Optional::from(None),
            crealm: ExplicitContextTag3::from(realm()),
            cname: ExplicitContextTag4::from(cname.clone()),
            ticket: ExplicitContextTag5::from(ticket(
                &sname,
                &self.service_key,
                &session,
                &cname,
                body.kdc_options.0,
            )),
            enc_part: ExplicitContextTag6::from(encrypted(sealed)),
        }))
    }

    /// The ticket granting ticket of the request: its session key and the name of the client.
    fn open_tgt(&self, padata: &Asn1SequenceOf<PaData>) -> (Vec<u8>, PrincipalName) {
        let item = padata
            .0
            .iter()
            .find(|item| item.padata_type.0.0 == PA_TGS_REQ_TYPE)
            .expect("PA-TGS-REQ");
        let ap_req: ApReq = picky_asn1_der::from_bytes(&item.padata_data.0.0).unwrap();
        let cipher = CipherSuite::Aes256CtsHmacSha196.cipher();
        let tgt = ap_req.0.ticket.0.0.enc_part.0;
        let plain = cipher
            .decrypt(&self.tgt_key, TICKET_REP, &tgt.cipher.0.0)
            .unwrap();
        let part: EncTicketPart = picky_asn1_der::from_bytes(&plain).unwrap();
        let session = part.0.key.0.key_value.0.0;
        // The authenticator proves that the client holds the session key.
        let sealed = ap_req.0.authenticator.0;
        let plain = cipher
            .decrypt(
                &session,
                TGS_REQ_PA_DATA_AP_REQ_AUTHENTICATOR,
                &sealed.cipher.0.0,
            )
            .unwrap();
        let _: Authenticator = picky_asn1_der::from_bytes(&plain).unwrap();
        (session, part.0.cname.0)
    }
}

fn has_timestamp(
    padata: &picky_asn1::wrapper::ExplicitContextTag3<Asn1SequenceOf<PaData>>,
) -> bool {
    padata
        .0
        .0
        .iter()
        .any(|item| item.padata_type.0.0 == PA_ENC_TIMESTAMP)
}

fn realm() -> Realm {
    Realm::from(IA5String::from_string(REALM.to_owned()).unwrap())
}

fn encrypted(sealed: Vec<u8>) -> EncryptedData {
    EncryptedData {
        etype: ExplicitContextTag0::from(integer(AES256)),
        kvno: Optional::from(None),
        cipher: ExplicitContextTag2::from(OctetStringAsn1::from(sealed)),
    }
}

/// The salt of the account, for the client to derive the key (PA-ETYPE-INFO2).
fn etype_info2() -> PaData {
    let entry = EtypeInfo2Entry {
        etype: ExplicitContextTag0::from(integer(AES256)),
        salt: Optional::from(Some(ExplicitContextTag1::from(KerberosStringAsn1::from(
            IA5String::from_string(format!("{REALM}{USER}")).unwrap(),
        )))),
        s2kparams: Optional::from(None),
    };
    PaData {
        padata_type: ExplicitContextTag1::from(IntegerAsn1::from(PA_ETYPE_INFO2_TYPE.to_vec())),
        padata_data: ExplicitContextTag2::from(OctetStringAsn1::from(
            picky_asn1_der::to_vec(&Asn1SequenceOf::from(vec![entry])).unwrap(),
        )),
    }
}

fn timestamp_method() -> PaData {
    PaData {
        padata_type: ExplicitContextTag1::from(IntegerAsn1::from(PA_ENC_TIMESTAMP.to_vec())),
        padata_data: ExplicitContextTag2::from(OctetStringAsn1::from(Vec::new())),
    }
}

fn enc_part(
    session: &[u8],
    nonce: IntegerAsn1,
    flags: KerberosFlags,
    sname: PrincipalName,
) -> EncKdcRepPart {
    let now = OffsetDateTime::now_utc();
    EncKdcRepPart {
        key: ExplicitContextTag0::from(EncryptionKey {
            key_type: ExplicitContextTag0::from(integer(AES256)),
            key_value: ExplicitContextTag1::from(OctetStringAsn1::from(session.to_vec())),
        }),
        last_req: ExplicitContextTag1::from(LastReq::from(vec![LastReqInner {
            lr_type: ExplicitContextTag0::from(integer(0)),
            lr_value: ExplicitContextTag1::from(time_of(now - Duration::hours(1))),
        }])),
        nonce: ExplicitContextTag2::from(nonce),
        key_expiration: Optional::from(None),
        flags: ExplicitContextTag4::from(flags),
        auth_time: ExplicitContextTag5::from(time_of(now)),
        start_time: Optional::from(None),
        end_time: ExplicitContextTag7::from(time_of(now + Duration::days(1))),
        renew_till: Optional::from(None),
        srealm: ExplicitContextTag9::from(realm()),
        sname: ExplicitContextTag10::from(sname),
        caddr: Optional::from(None),
        encrypted_pa_data: Optional::from(None),
    }
}

/// A ticket for `sname`, sealed with the key of that service.
fn ticket(
    sname: &PrincipalName,
    service_key: &[u8],
    session: &[u8],
    cname: &PrincipalName,
    flags: KerberosFlags,
) -> Ticket {
    let now = OffsetDateTime::now_utc();
    let part = EncTicketPart::from(EncTicketPartInner {
        flags: ExplicitContextTag0::from(flags),
        key: ExplicitContextTag1::from(EncryptionKey {
            key_type: ExplicitContextTag0::from(integer(AES256)),
            key_value: ExplicitContextTag1::from(OctetStringAsn1::from(session.to_vec())),
        }),
        crealm: ExplicitContextTag2::from(realm()),
        cname: ExplicitContextTag3::from(cname.clone()),
        transited: ExplicitContextTag4::from(TransitedEncoding {
            tr_type: ExplicitContextTag0::from(integer(0)),
            contents: ExplicitContextTag1::from(OctetStringAsn1::from(vec![1])),
        }),
        auth_time: ExplicitContextTag5::from(time_of(now)),
        starttime: Optional::from(None),
        endtime: ExplicitContextTag7::from(time_of(now + Duration::days(1))),
        renew_till: Optional::from(None),
        caddr: Optional::from(None),
        authorization_data: Optional::from(None),
    });
    let sealed = CipherSuite::Aes256CtsHmacSha196
        .cipher()
        .encrypt(
            service_key,
            TICKET_REP,
            &picky_asn1_der::to_vec(&part).unwrap(),
        )
        .unwrap();
    Ticket::from(TicketInner {
        tkt_vno: ExplicitContextTag0::from(IntegerAsn1(vec![KERBEROS_VERSION])),
        realm: ExplicitContextTag1::from(realm()),
        sname: ExplicitContextTag2::from(sname.clone()),
        enc_part: ExplicitContextTag3::from(encrypted(sealed)),
    })
}
