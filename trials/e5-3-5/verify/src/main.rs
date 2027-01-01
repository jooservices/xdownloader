// Throwaway trial XDWL-276: verify a minisign signature with the crate `minisign-verify`.
// Usage: verify <public-key-file> <signature-file> <rules-file>
use minisign_verify::{PublicKey, Signature};
use std::path::Path;
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let key = PublicKey::from_file(Path::new(&a[1])).expect("public key");
    let sig = Signature::from_file(Path::new(&a[2])).expect("signature");
    let data = std::fs::read(&a[3]).expect("rules");
    let start = Instant::now();
    let mut ok = 0;
    for _ in 0..1000 {
        if key.verify(&data, &sig, false).is_ok() {
            ok += 1;
        }
    }
    let per = start.elapsed().as_micros() / 1000;
    let mut bad = data.clone();
    bad[10] ^= 1;
    let tampered = key.verify(&bad, &sig, false).is_err();
    println!("verified {ok}/1000, {per} us each, tampered file refused: {tampered}");
}
