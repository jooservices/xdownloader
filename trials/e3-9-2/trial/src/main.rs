//! Throwaway trial of XDWL-182: one encrypted file of secrets, three ways to get its key.
//! Prints codes like the engine would (`secrets.locked`, `secrets.denied`, `secrets.missing`); never prints a value or a key.
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path, process::ExitCode, time::Instant};

const DATA: &str = "secrets.json";
const CHECK: &[u8] = b"xdl-check-v1";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 || !text.is_ascii() {
        return None;
    }
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok())
        .collect()
}
fn random(count: usize) -> Vec<u8> {
    let mut bytes = vec![0; count];
    getrandom::fill(&mut bytes).expect("random bytes");
    bytes
}

/// Why a key cannot be used: the same three words as `SecretError` of xd-core.
enum Fail {
    Locked(&'static str),
    Denied(&'static str),
    Missing,
}
fn code(f: &Fail) -> String {
    match f {
        Fail::Locked(why) => format!("secrets.locked reason={why}"),
        Fail::Denied(why) => format!("secrets.denied reason={why}"),
        Fail::Missing => "secrets.missing".into(),
    }
}

/// A raw key: 64 hexadecimal characters (32 random bytes).
fn raw_key(text: &str) -> Result<[u8; 32], Fail> {
    let bytes = unhex(text.trim()).ok_or(Fail::Denied("key_format"))?;
    bytes.try_into().map_err(|_| Fail::Denied("key_format"))
}

fn argon(pass: &str, salt: &[u8], m: u32, t: u32) -> [u8; 32] {
    let params = Params::new(m, t, 1, Some(32)).expect("params");
    let mut out = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(pass.as_bytes(), salt, &mut out)
        .expect("argon2");
    out
}

/// Where the key comes from. `file:PATH`, `env:NAME`, `stdin`.
fn get_key(mode: &str, store: &mut Value, data_exists: bool) -> Result<[u8; 32], Fail> {
    if let Some(path) = mode.strip_prefix("file:") {
        return match fs::read_to_string(path) {
            Ok(text) => raw_key(&text),
            // A missing key file with data beside it is a lost key, never a reason to make a new one.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && data_exists => {
                Err(Fail::Locked("key_file_missing"))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => create_key_file(path),
            Err(_) => Err(Fail::Locked("key_file_unreadable")),
        };
    }
    if let Some(name) = mode.strip_prefix("env:") {
        let text = std::env::var(name).map_err(|_| Fail::Locked("env_not_set"))?;
        return raw_key(&text);
    }
    if mode == "stdin" {
        let mut line = String::new();
        std::io::stdin().read_to_string(&mut line).ok();
        let pass = line.trim_end_matches(['\n', '\r']);
        if pass.is_empty() {
            return Err(Fail::Locked("no_password"));
        }
        let (m, t) = (19456, 2);
        let salt = match store["salt"].as_str().and_then(unhex) {
            Some(salt) => salt,
            None => {
                let salt = random(16);
                store["salt"] = json!(hex(&salt));
                salt
            }
        };
        store["kdf"] = json!({"name": "argon2id", "m_kib": m, "t": t, "p": 1});
        return Ok(argon(pass, &salt, m, t));
    }
    Err(Fail::Locked("unknown_mode"))
}

fn create_key_file(path: &str) -> Result<[u8; 32], Fail> {
    use std::io::Write;
    let key: [u8; 32] = random(32).try_into().expect("32");
    let mut open = fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let mut file = open.open(path).map_err(|_| Fail::Locked("key_file_unwritable"))?;
    file.write_all(hex(&key).as_bytes())
        .map_err(|_| Fail::Locked("key_file_unwritable"))?;
    println!("key_file=created");
    Ok(key)
}

fn seal(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> String {
    let cipher = XChaCha20Poly1305::new(key.into());
    let nonce = random(24);
    let ct = cipher
        
        .encrypt(&XNonce::try_from(nonce.as_slice()).expect("24"), Payload { msg: plain, aad })
        .expect("seal");
    format!("{}{}", hex(&nonce), hex(&ct))
}
fn open(key: &[u8; 32], aad: &[u8], sealed: &str) -> Result<Vec<u8>, Fail> {
    let raw = unhex(sealed).filter(|r| r.len() > 24).ok_or(Fail::Denied("damaged"))?;
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(&XNonce::try_from(&raw[..24]).map_err(|_| Fail::Denied("damaged"))?, Payload { msg: &raw[24..], aad })
        .map_err(|_| Fail::Denied("wrong_key_or_damaged"))
}

fn run(dir: &Path, mode: &str, cmd: &str, args: &[String]) -> Result<(), Fail> {
    let path = dir.join(DATA);
    let existing = fs::read_to_string(&path).ok();
    let mut store: Value = existing
        .as_deref()
        .and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or_else(|| json!({"v": 1, "items": {}}));
    let start = Instant::now();
    let key = get_key(mode, &mut store, existing.is_some())?;
    println!("key_ms={}", start.elapsed().as_millis());
    // The check value shows a wrong key before any entry is touched.
    match store["check"].as_str() {
        Some(check) => {
            open(&key, b"check", check)?;
        }
        None => store["check"] = json!(seal(&key, b"check", CHECK)),
    }
    let name = args.first().map(String::as_str).unwrap_or("");
    match cmd {
        "put" => {
            let value = std::env::var("XDL_TRIAL_VALUE").map_err(|_| Fail::Missing)?;
            store["items"][name] = json!(seal(&key, name.as_bytes(), value.as_bytes()));
            fs::write(&path, serde_json::to_string(&store).expect("json")).map_err(|_| Fail::Locked("data_unwritable"))?;
            println!("put name={name} ok");
        }
        "get" => {
            let sealed = store["items"][name].as_str().ok_or(Fail::Missing)?;
            let plain = open(&key, name.as_bytes(), sealed)?;
            let same = std::env::var("XDL_TRIAL_VALUE").map(|v| v.as_bytes() == plain.as_slice());
            println!("get name={name} ok len={} same_as_expected={:?}", plain.len(), same.ok());
        }
        _ => println!("open ok"),
    }
    Ok(())
}

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: vault-trial <data-dir> <file:PATH|env:NAME|stdin> <put|get|open> [name]");
        return ExitCode::from(2);
    }
    match run(Path::new(&a[1]), &a[2], &a[3], &a[4..]) {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => {
            println!("{}", code(&f));
            ExitCode::from(1)
        }
    }
}
