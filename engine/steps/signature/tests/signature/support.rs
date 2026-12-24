//! Keys, signatures and fakes for the tests: nothing real is contacted and nothing outside a temporary folder is read.
use async_trait::async_trait;
use pgp::{
    composed::{
        ArmorOptions, DetachedSignature, EncryptionCaps, KeyType, SecretKeyParamsBuilder,
        SignedPublicKey, SignedSecretKey, SubkeyParamsBuilder,
    },
    crypto::hash::HashAlgorithm,
    packet::{Subpacket, SubpacketData},
    ser::Serialize,
    types::{KeyDetails, Password},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::sync::watch;
use xd_core::{
    control::{Secret, SecretError, Secrets, Snapshot, State, Stop},
    lane::{Lane, Lanes},
    step::StepContext,
};
use xd_step_signature::{Signature, SignatureKeys, SignatureSettings, SignatureSink, Signed};

pub const BODY: &[u8] = b"the bytes the publisher signed\n";

/// A minisign key pair; `key` is the text of the `.pub` file, `id` how minisign shows it.
pub struct Minisign {
    pair: minisign::KeyPair,
    pub key: String,
    pub id: String,
}
pub fn minisign_pair() -> Minisign {
    let pair =
        minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519).unwrap();
    let key = pair.pk.to_box().unwrap().into_string();
    let mut id = pair.pk.keynum().to_vec();
    id.reverse();
    let id = id.iter().map(|b| format!("{b:02X}")).collect();
    Minisign { pair, key, id }
}
impl Minisign {
    /// The key id in the order of the files.
    pub fn keynum(&self) -> Vec<u8> {
        self.pair.pk.keynum().to_vec()
    }
    pub fn sign(&self, data: &[u8]) -> String {
        minisign::sign(
            Some(&self.pair.pk),
            &self.pair.sk,
            data,
            Some("trusted"),
            Some("untrusted"),
        )
        .unwrap()
        .into_string()
    }
}

/// An OpenPGP key with a signing subkey.
pub struct Pgp {
    secret: SignedSecretKey,
    pub public: Vec<u8>,
    pub binary_public: Vec<u8>,
    pub fingerprint: String,
}
pub fn pgp_pair() -> Pgp {
    let mut rng = rand::rng();
    let mut sub = SubkeyParamsBuilder::default();
    sub.key_type(KeyType::Ed25519Legacy)
        .can_sign(true)
        .can_encrypt(EncryptionCaps::None)
        .can_authenticate(false);
    let mut params = SecretKeyParamsBuilder::default();
    params
        .key_type(KeyType::Ed25519Legacy)
        .can_certify(true)
        .can_sign(true)
        .primary_user_id("Publisher <publisher@example.com>".into())
        .subkeys(vec![sub.build().unwrap()]);
    let secret = params.build().unwrap().generate(&mut rng).unwrap();
    let public = SignedPublicKey::from(secret.clone());
    Pgp {
        public: public.to_armored_bytes(ArmorOptions::default()).unwrap(),
        binary_public: public.to_bytes().unwrap(),
        fingerprint: secret
            .fingerprint()
            .as_ref()
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect(),
        secret,
    }
}
impl Pgp {
    fn detached(&self, data: &[u8], subkey: bool) -> DetachedSignature {
        let mut rng = rand::rng();
        let password = Password::empty();
        if subkey {
            let key = &self.secret.secret_subkeys[0].key;
            DetachedSignature::sign_binary_data(
                &mut rng,
                key,
                &password,
                HashAlgorithm::Sha256,
                data,
            )
            .unwrap()
        } else {
            DetachedSignature::sign_binary_data(
                &mut rng,
                &self.secret.primary_key,
                &password,
                HashAlgorithm::Sha256,
                data,
            )
            .unwrap()
        }
    }
    pub fn sign(&self, data: &[u8]) -> Vec<u8> {
        self.detached(data, false)
            .to_armored_bytes(ArmorOptions::default())
            .unwrap()
    }
    pub fn sign_binary(&self, data: &[u8]) -> Vec<u8> {
        self.detached(data, false).to_bytes().unwrap()
    }
    pub fn sign_with_subkey(&self, data: &[u8]) -> Vec<u8> {
        self.detached(data, true).to_bytes().unwrap()
    }
    /// A signature that names its issuer only by the given subpackets.
    pub fn sign_naming(
        &self,
        data: &[u8],
        hashed: Vec<SubpacketData>,
        unhashed: Vec<SubpacketData>,
    ) -> Vec<u8> {
        let list = |items: Vec<SubpacketData>| {
            items
                .into_iter()
                .map(|item| Subpacket::regular(item).unwrap())
                .collect()
        };
        let config = pgp::composed::SubpacketConfig::UserDefined {
            hashed: list(hashed),
            unhashed: list(unhashed),
        };
        let mut rng = rand::rng();
        DetachedSignature::sign_binary_data_with_subpackets(
            &mut rng,
            &self.secret.primary_key,
            &Password::empty(),
            HashAlgorithm::Sha256,
            data,
            config,
        )
        .unwrap()
        .to_bytes()
        .unwrap()
    }
    pub fn key_id(&self) -> pgp::types::KeyId {
        self.secret.legacy_key_id()
    }
}

#[derive(Default)]
pub struct Keys {
    pub minisign: Vec<String>,
    pub openpgp: Vec<Vec<u8>>,
}
#[async_trait]
impl SignatureKeys for Keys {
    async fn minisign(&self) -> Vec<String> {
        self.minisign.clone()
    }
    async fn openpgp(&self) -> Vec<Vec<u8>> {
        self.openpgp.clone()
    }
}

pub struct Settings(pub bool);
#[async_trait]
impl SignatureSettings for Settings {
    async fn enabled(&self) -> bool {
        self.0
    }
}

#[derive(Default)]
pub struct Sink(Mutex<Vec<String>>);
#[async_trait]
impl SignatureSink for Sink {
    async fn record(&self, download: &str, state: &Signed) {
        self.0
            .lock()
            .unwrap()
            .push(format!("record {download} {}", state.verified()));
    }
    async fn log(&self, download: &str, code: &str) {
        self.0
            .lock()
            .unwrap()
            .push(format!("log {download} {code}"));
    }
}
impl Sink {
    pub fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

/// Both services answer "nothing here"; the step never needs them.
struct Nothing;
#[async_trait]
impl Secrets for Nothing {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        Err(SecretError::Missing)
    }
    async fn put(&self, _: &str, _: Secret) -> Result<String, SecretError> {
        Err(SecretError::Denied)
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Err(SecretError::Missing)
    }
}
#[async_trait]
impl Lanes for Nothing {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        Vec::new()
    }
    async fn changed(&self) {}
}

fn snapshot() -> Snapshot {
    Snapshot {
        id: "dl_01".into(),
        owner: "local".into(),
        revision: 1,
        name: "file".into(),
        by: "user".into(),
        state: State::Completed,
        hold: None,
        failure: None,
        paused_by: None,
        group: None,
        size: None,
        done: 0,
        added_at: 0,
        target: Default::default(),
        request: Default::default(),
        desired: Default::default(),
        plan: Default::default(),
    }
}

pub struct Rig {
    pub step: Signature,
    pub sink: Arc<Sink>,
    snapshot: Snapshot,
    _stop: watch::Sender<bool>,
    stop: Stop,
}
pub fn rig(enabled: bool, keys: Keys) -> Rig {
    let sink = Arc::new(Sink::default());
    let (tx, rx) = watch::channel(false);
    Rig {
        step: Signature::new(Arc::new(Settings(enabled)), Arc::new(keys), sink.clone()),
        sink,
        snapshot: snapshot(),
        _stop: tx,
        stop: Stop(rx),
    }
}
impl Rig {
    pub async fn run(&self, files: Vec<PathBuf>) -> Result<Vec<PathBuf>, xd_core::step::StepError> {
        use xd_core::step::Step;
        let cx = StepContext {
            download: &self.snapshot,
            secrets: &Nothing,
            lanes: &Nothing,
            stop: self.stop.clone(),
        };
        self.step.run(files, &serde_json::Value::Null, cx).await
    }
}

/// Writes `name` with `content` in `dir` and returns its path.
pub fn put(dir: &Path, name: &str, content: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    path
}
