//! The two checks with real keys and signatures made on the fly.

use crate::support::{BODY, minisign_pair, pgp_pair, put};
use base64::{Engine, engine::general_purpose::STANDARD};
use pgp::packet::SubpacketData;
use xd_step_signature::{Signed, check_gpg, check_minisign};

fn changed() -> Vec<u8> {
    let mut data = BODY.to_vec();
    data[0] ^= 1;
    data
}

#[test]
fn minisign_unchanged_file_is_valid() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let pair = minisign_pair();
    let result = check_minisign(&file, &pair.sign(BODY), std::slice::from_ref(&pair.key));
    assert_eq!(result, Ok(Signed::Valid { key: pair.id }));
}

#[test]
fn minisign_one_changed_byte_is_invalid_with_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", &changed());
    let pair = minisign_pair();
    let result = check_minisign(&file, &pair.sign(BODY), std::slice::from_ref(&pair.key));
    assert_eq!(result, Ok(Signed::Invalid { key: pair.id }));
}

#[test]
fn minisign_second_line_of_the_key_is_enough() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let pair = minisign_pair();
    let line = pair.key.lines().nth(1).unwrap().to_string();
    let result = check_minisign(&file, &pair.sign(BODY), &[line]);
    assert_eq!(result, Ok(Signed::Valid { key: pair.id }));
}

#[test]
fn minisign_unknown_key_is_never_valid() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let (signer, other) = (minisign_pair(), minisign_pair());
    let signature = signer.sign(BODY);
    let result = check_minisign(&file, &signature, &[other.key]);
    assert_eq!(
        result,
        Ok(Signed::UnknownKey {
            key: signer.id.clone()
        })
    );
    let result = check_minisign(&file, &signature, &[]);
    assert_eq!(result, Ok(Signed::UnknownKey { key: signer.id }));
}

#[test]
fn minisign_keys_that_cannot_be_read_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let pair = minisign_pair();
    let keys = vec![
        String::new(),
        "not base64 !".into(),
        "AAAA".into(),
        pair.key.clone(),
    ];
    let result = check_minisign(&file, &pair.sign(BODY), &keys);
    assert_eq!(result, Ok(Signed::Valid { key: pair.id }));
}

#[test]
fn minisign_signature_that_cannot_be_read_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let short = STANDARD.encode([b'E', b'd', 1, 2, 3, 4, 5, 6, 7, 8]);
    for text in [
        "",
        "comment only",
        "comment\n!!!",
        &format!("comment\n{short}"),
    ] {
        let failure = check_minisign(&file, text, &[]).unwrap_err();
        assert_eq!(failure.code, "signature.unreadable");
        assert_eq!(failure.values["what"], "signature");
    }
}

#[test]
fn minisign_key_with_the_right_id_but_an_unknown_algorithm_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let pair = minisign_pair();
    let mut bytes = vec![b'X', b'X'];
    bytes.extend_from_slice(&pair.keynum());
    bytes.extend_from_slice(&[0; 32]);
    let failure = check_minisign(&file, &pair.sign(BODY), &[STANDARD.encode(bytes)]).unwrap_err();
    assert_eq!(failure.code, "signature.unreadable");
    assert_eq!(failure.values["what"], "key");
}

#[test]
fn minisign_signature_of_the_old_unhashed_kind_is_not_supported() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let pair = minisign_pair();
    let mut signature = vec![b'E', b'd'];
    signature.extend_from_slice(&pair.keynum());
    signature.extend_from_slice(&[7; 64]);
    let text = format!(
        "untrusted comment: old\n{}\ntrusted comment: old\n{}\n",
        STANDARD.encode(signature),
        STANDARD.encode([7; 64])
    );
    let failure = check_minisign(&file, &text, &[pair.key]).unwrap_err();
    assert_eq!(failure.code, "signature.unsupported");
    assert_eq!(failure.values["key"], pair.id);
}

#[test]
fn minisign_file_that_cannot_be_read_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let pair = minisign_pair();
    let signature = pair.sign(BODY);
    for file in [dir.path().join("missing.bin"), dir.path().to_path_buf()] {
        let failure =
            check_minisign(&file, &signature, std::slice::from_ref(&pair.key)).unwrap_err();
        assert_eq!(failure.code, "signature.unreadable");
        assert_eq!(failure.values["what"], "file");
    }
}

#[test]
fn gpg_unchanged_file_is_valid_with_armored_or_binary_data() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let pair = pgp_pair();
    let valid = Ok(Signed::Valid {
        key: pair.fingerprint.clone(),
    });
    assert_eq!(
        check_gpg(&file, &pair.sign(BODY), std::slice::from_ref(&pair.public)),
        valid
    );
    assert_eq!(
        check_gpg(
            &file,
            &pair.sign_binary(BODY),
            std::slice::from_ref(&pair.binary_public)
        ),
        valid
    );
}

#[test]
fn gpg_one_changed_byte_is_invalid_with_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", &changed());
    let pair = pgp_pair();
    let result = check_gpg(&file, &pair.sign(BODY), std::slice::from_ref(&pair.public));
    assert_eq!(
        result,
        Ok(Signed::Invalid {
            key: pair.fingerprint
        })
    );
}

#[test]
fn gpg_signature_of_a_subkey_names_the_key_of_the_user() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let pair = pgp_pair();
    let result = check_gpg(
        &file,
        &pair.sign_with_subkey(BODY),
        std::slice::from_ref(&pair.public),
    );
    assert_eq!(
        result,
        Ok(Signed::Valid {
            key: pair.fingerprint
        })
    );
}

#[test]
fn gpg_unknown_key_is_never_valid() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let (signer, other) = (pgp_pair(), pgp_pair());
    let signature = signer.sign(BODY);
    let result = check_gpg(&file, &signature, std::slice::from_ref(&other.public));
    assert_eq!(
        result,
        Ok(Signed::UnknownKey {
            key: signer.fingerprint.clone()
        })
    );
    let result = check_gpg(
        &file,
        &signature,
        &[
            b"garbage".to_vec(),
            b"-----BEGIN PGP PUBLIC KEY BLOCK-----".to_vec(),
        ],
    );
    assert_eq!(
        result,
        Ok(Signed::UnknownKey {
            key: signer.fingerprint
        })
    );
}

#[test]
fn gpg_issuer_may_be_only_a_key_id_or_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    let (signer, other) = (pgp_pair(), pgp_pair());
    let id = || vec![SubpacketData::IssuerKeyId(signer.key_id())];
    let by_id = signer.sign_naming(BODY, vec![], id());
    let result = check_gpg(&file, &by_id, std::slice::from_ref(&signer.public));
    assert_eq!(
        result,
        Ok(Signed::Valid {
            key: signer.fingerprint.clone()
        })
    );
    let result = check_gpg(&file, &by_id, std::slice::from_ref(&other.public));
    let key = signer
        .key_id()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    assert_eq!(result, Ok(Signed::UnknownKey { key }));
    let nameless = signer.sign_naming(BODY, vec![], vec![]);
    let result = check_gpg(&file, &nameless, std::slice::from_ref(&signer.public));
    assert_eq!(result, Ok(Signed::UnknownKey { key: String::new() }));
}

#[test]
fn gpg_signature_that_cannot_be_read_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = put(dir.path(), "a.bin", BODY);
    for data in [
        &b""[..],
        b"garbage",
        b"-----BEGIN PGP SIGNATURE-----\n\nnope\n-----END PGP SIGNATURE-----\n",
    ] {
        let failure = check_gpg(&file, data, &[]).unwrap_err();
        assert_eq!(failure.code, "signature.unreadable");
        assert_eq!(failure.values["what"], "signature");
    }
}

#[test]
fn gpg_file_that_cannot_be_read_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let pair = pgp_pair();
    let signature = pair.sign(BODY);
    for file in [dir.path().join("missing.bin"), dir.path().to_path_buf()] {
        let failure = check_gpg(&file, &signature, std::slice::from_ref(&pair.public)).unwrap_err();
        assert_eq!(failure.code, "signature.unreadable");
        assert_eq!(failure.values["what"], "file");
    }
}
