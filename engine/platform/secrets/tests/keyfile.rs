//! Unit and integration tests for `KeyFileVault` (XDWL-187 AC1–AC4).
use std::fs;
use std::path::Path;

use tokio::task::JoinSet;
use xd_core::control::{Secret, SecretError, Secrets};
use xd_platform_secrets::file::DATA_FILE;
use xd_platform_secrets::{KeyFileVault, parse_hex_key};

fn random_hex_key() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("random bytes");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[cfg(unix)]
fn is_closed(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(file).unwrap().permissions().mode() & 0o777 == 0o600
}

#[cfg(windows)]
fn is_closed(file: &Path) -> bool {
    let out = std::process::Command::new("icacls")
        .arg(file)
        .output()
        .expect("icacls runs");
    String::from_utf8_lossy(&out.stdout).matches(":(").count() == 1
}

// AC1: copying the home folder without the key reveals no passwords and locks every operation.
#[tokio::test]
async fn copied_home_without_key_is_locked_and_hides_names_and_values() {
    let home = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let key_path = keys.path().join("secrets.key");
    let vault = KeyFileVault::new(home.path(), &key_path);

    let site_ref = "site/lms.hust.edu.vn";
    let site_val = "Passw0rd!x1";
    let bot_ref = "setting/bot/bot_token";
    let bot_val = "T0ken-Vq7";

    assert_eq!(
        vault.put(site_ref, Secret(site_val.into())).await.unwrap(),
        site_ref
    );
    assert_eq!(
        vault.put(bot_ref, Secret(bot_val.into())).await.unwrap(),
        bot_ref
    );

    // Verify encrypted bytes of secrets.bin: magic, length, no plaintext names or values.
    let data = fs::read(home.path().join(DATA_FILE)).unwrap();
    assert_eq!(&data[..6], b"XDSEC1");
    for forbidden in [site_val, bot_val, site_ref, bot_ref] {
        assert!(!contains_bytes(&data, forbidden.as_bytes()), "{forbidden}");
    }
    let expected_json = format!(r#"{{"{bot_ref}":"{bot_val}","{site_ref}":"{site_val}"}}"#);
    assert_eq!(data.len(), expected_json.len() + 6 + 24 + 16);

    // Copy home folder alone to a fresh folder, open with a non-existent key path.
    let copy = tempfile::tempdir().unwrap();
    fs::copy(home.path().join(DATA_FILE), copy.path().join(DATA_FILE)).unwrap();
    let missing_key_dir = tempfile::tempdir().unwrap();
    let missing_key = missing_key_dir.path().join("missing.key");
    let copied_vault = KeyFileVault::new(copy.path(), &missing_key);

    assert_eq!(
        copied_vault.open(site_ref).await.unwrap_err(),
        SecretError::Locked
    );
    assert_eq!(
        copied_vault
            .put("site/other", Secret("abc".into()))
            .await
            .unwrap_err(),
        SecretError::Locked
    );
    assert_eq!(
        copied_vault.remove(site_ref).await.unwrap_err(),
        SecretError::Locked
    );
    assert!(!missing_key.exists());
    assert_eq!(fs::read(copy.path().join(DATA_FILE)).unwrap(), data);
}

// AC2: put -> open -> replace -> remove -> open lifecycle, plus remove of absent name.
#[tokio::test]
async fn put_open_replace_remove_round_trip() {
    let home = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let key_path = keys.path().join("secrets.key");
    let vault = KeyFileVault::new(home.path(), &key_path);

    // Removing before anything exists is Ok.
    assert_eq!(vault.remove("site/never").await, Ok(()));

    assert_eq!(
        vault
            .put("site/a", Secret("first-v1".into()))
            .await
            .unwrap(),
        "site/a"
    );
    assert_eq!(vault.open("site/a").await.unwrap().0, "first-v1");
    let first_bytes = fs::read(home.path().join(DATA_FILE)).unwrap();

    assert_eq!(
        vault
            .put("site/a", Secret("second-v2".into()))
            .await
            .unwrap(),
        "site/a"
    );
    assert_eq!(vault.open("site/a").await.unwrap().0, "second-v2");
    let second_bytes = fs::read(home.path().join(DATA_FILE)).unwrap();
    // Fresh 24-byte nonce on every write.
    assert_ne!(&first_bytes[6..30], &second_bytes[6..30]);

    // Removing a name that was never saved while data exists is Ok.
    assert_eq!(vault.remove("site/unknown").await, Ok(()));

    assert_eq!(vault.remove("site/a").await, Ok(()));
    assert_eq!(
        vault.open("site/a").await.unwrap_err(),
        SecretError::Missing
    );

    // After removing the last entry, secrets.bin still exists and holds encrypted "{}".
    let empty_bytes = fs::read(home.path().join(DATA_FILE)).unwrap();
    assert_eq!(empty_bytes.len(), 2 + 6 + 24 + 16);
}

// AC2: first put creates key file (64 lower hex, no newline, 0600) and secrets.bin (0600),
// nothing with the key in home, and a second vault reuses the same key file.
#[tokio::test]
async fn first_put_creates_closed_key_file_and_second_vault_reuses_it() {
    let home = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let key_path = keys.path().join("vault.key");
    let vault = KeyFileVault::new(home.path(), &key_path);

    vault.put("site/a", Secret("val-1".into())).await.unwrap();

    let key_text = fs::read_to_string(&key_path).unwrap();
    assert_eq!(key_text.len(), 64);
    assert!(
        key_text
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    );
    assert!(is_closed(&key_path));

    let data_path = home.path().join(DATA_FILE);
    assert!(is_closed(&data_path));

    // No file in home holds the key.
    for entry in fs::read_dir(home.path()).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        assert!(!contains_bytes(&bytes, key_text.as_bytes()));
    }

    // A second vault on the same paths reuses the key without replacing it.
    let second = KeyFileVault::new(home.path(), &key_path);
    second.put("site/b", Secret("val-2".into())).await.unwrap();
    assert_eq!(fs::read_to_string(&key_path).unwrap(), key_text);
    assert_eq!(second.open("site/a").await.unwrap().0, "val-1");
    assert_eq!(second.open("site/b").await.unwrap().0, "val-2");
}

// AC3: deleting key file locks all calls and never makes a new key; restoring it works at once.
#[tokio::test]
async fn deleted_key_locks_until_restored_without_restart() {
    let home = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let key_path = keys.path().join("vault.key");
    let vault = KeyFileVault::new(home.path(), &key_path);

    vault
        .put("site/a", Secret("secret-val".into()))
        .await
        .unwrap();
    let saved_key = fs::read_to_string(&key_path).unwrap();
    fs::remove_file(&key_path).unwrap();

    assert_eq!(vault.open("site/a").await.unwrap_err(), SecretError::Locked);
    assert_eq!(
        vault
            .put("site/b", Secret("other".into()))
            .await
            .unwrap_err(),
        SecretError::Locked
    );
    assert_eq!(
        vault.remove("site/a").await.unwrap_err(),
        SecretError::Locked
    );
    assert!(!key_path.exists());

    // Restore the exact same 64 characters; the same vault instance works immediately.
    fs::write(&key_path, &saved_key).unwrap();
    assert_eq!(vault.open("site/a").await.unwrap().0, "secret-val");
}

// AC3: replacing the key with another random key denies all calls and leaves secrets.bin untouched.
#[tokio::test]
async fn wrong_key_denies_and_leaves_data_untouched() {
    let home = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let key_path = keys.path().join("vault.key");
    let vault = KeyFileVault::new(home.path(), &key_path);

    vault
        .put("site/a", Secret("orig-val".into()))
        .await
        .unwrap();
    let orig_key = fs::read_to_string(&key_path).unwrap();
    let orig_data = fs::read(home.path().join(DATA_FILE)).unwrap();

    let mut other_key = random_hex_key();
    while other_key == orig_key {
        other_key = random_hex_key();
    }
    fs::write(&key_path, &other_key).unwrap();

    assert_eq!(vault.open("site/a").await.unwrap_err(), SecretError::Denied);
    assert_eq!(
        vault.put("site/b", Secret("new".into())).await.unwrap_err(),
        SecretError::Denied
    );
    assert_eq!(
        vault.remove("site/a").await.unwrap_err(),
        SecretError::Denied
    );
    assert_eq!(fs::read(home.path().join(DATA_FILE)).unwrap(), orig_data);

    fs::write(&key_path, &orig_key).unwrap();
    assert_eq!(vault.open("site/a").await.unwrap().0, "orig-val");
}

// AC3: bad key formats and unreadable key file give Denied; valid key with newline or uppercase works.
#[tokio::test]
async fn bad_key_formats_are_denied_and_whitespace_or_uppercase_is_accepted() {
    let home = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let key_path = keys.path().join("vault.key");
    let vault = KeyFileVault::new(home.path(), &key_path);

    vault.put("site/a", Secret("ok-val".into())).await.unwrap();
    let good_key = fs::read_to_string(&key_path).unwrap();

    let short = good_key[..63].to_owned();
    let long = format!("{good_key}0");
    let non_hex = format!("{}g", &good_key[..63]);
    let invalid: [&[u8]; 6] = [
        b"",
        b"not-a-key",
        short.as_bytes(),
        long.as_bytes(),
        non_hex.as_bytes(),
        &[0xff; 64],
    ];
    for bytes in invalid {
        fs::write(&key_path, bytes).unwrap();
        assert_eq!(vault.open("site/a").await.unwrap_err(), SecretError::Denied);
        assert_eq!(
            vault.put("site/a", Secret("x".into())).await.unwrap_err(),
            SecretError::Denied
        );
        assert_eq!(
            vault.remove("site/a").await.unwrap_err(),
            SecretError::Denied
        );
    }

    // Key file that cannot be read (a directory instead of a file -> not NotFound).
    fs::remove_file(&key_path).unwrap();
    fs::create_dir(&key_path).unwrap();
    assert_eq!(vault.open("site/a").await.unwrap_err(), SecretError::Denied);
    fs::remove_dir(&key_path).unwrap();

    // Valid 64 hex chars followed by newline, and uppercase with surrounding whitespace.
    for variant in [
        format!("{good_key}\n"),
        format!("  {}\r\n", good_key.to_ascii_uppercase()),
    ] {
        fs::write(&key_path, &variant).unwrap();
        assert_eq!(vault.open("site/a").await.unwrap().0, "ok-val");
    }

    // Direct parse_hex_key check.
    assert_eq!(parse_hex_key(good_key.as_bytes()), Some(good_key.as_str()));
    assert_eq!(parse_hex_key(b"short"), None);
}

// AC3: damaged or truncated secrets.bin gives Denied and never panics.
#[tokio::test]
async fn damaged_or_truncated_data_file_is_denied() {
    let home = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let key_path = keys.path().join("vault.key");
    let vault = KeyFileVault::new(home.path(), &key_path);

    vault
        .put("site/a", Secret("data-val".into()))
        .await
        .unwrap();
    let data_path = home.path().join(DATA_FILE);
    let good = fs::read(&data_path).unwrap();

    // Flip one byte in magic, nonce, ciphertext, and tag.
    let positions = [0, 6, 30, good.len() - 1];
    for pos in positions {
        let mut bad = good.clone();
        bad[pos] ^= 0x01;
        fs::write(&data_path, &bad).unwrap();
        assert_eq!(
            vault.open("site/a").await.unwrap_err(),
            SecretError::Denied,
            "byte {pos}"
        );
    }

    // Truncated files: 0, 5, 40, and 45 bytes (below 6 + 24 + 16 = 46).
    for len in [0, 5, 40, 45] {
        fs::write(&data_path, &good[..len]).unwrap();
        assert_eq!(
            vault.open("site/a").await.unwrap_err(),
            SecretError::Denied,
            "len {len}"
        );
    }

    // Restore valid data and confirm it works again.
    fs::write(&data_path, &good).unwrap();
    assert_eq!(vault.open("site/a").await.unwrap().0, "data-val");
}

// AC3: empty state (no key, no data): open -> Missing, missing key folder on put -> Locked without creating folder,
// existing data without key -> put Locked without making key.
#[tokio::test]
async fn empty_state_missing_key_folder_and_existing_data_without_key() {
    let home = tempfile::tempdir().unwrap();
    let keys_parent = tempfile::tempdir().unwrap();
    let missing_dir = keys_parent.path().join("unmounted");
    let missing_key = missing_dir.join("secrets.key");
    let vault = KeyFileVault::new(home.path(), &missing_key);

    assert_eq!(
        vault.open("site/a").await.unwrap_err(),
        SecretError::Missing
    );
    assert_eq!(vault.remove("site/a").await, Ok(()));
    assert_eq!(
        vault.put("site/a", Secret("v".into())).await.unwrap_err(),
        SecretError::Locked
    );
    assert!(!missing_dir.exists());

    // Pre-existing key file (e.g. Docker Compose secret) with no secrets.bin yet:
    let existing_key = keys_parent.path().join("compose.key");
    let key_hex = random_hex_key();
    fs::write(&existing_key, &key_hex).unwrap();
    let with_existing = KeyFileVault::new(home.path(), &existing_key);
    assert_eq!(
        with_existing.open("site/a").await.unwrap_err(),
        SecretError::Missing
    );
    assert_eq!(with_existing.remove("site/a").await, Ok(()));
    assert_eq!(
        with_existing
            .put("site/a", Secret("from-compose".into()))
            .await
            .unwrap(),
        "site/a"
    );
    assert_eq!(fs::read_to_string(&existing_key).unwrap(), key_hex);
    assert_eq!(
        with_existing.open("site/a").await.unwrap().0,
        "from-compose"
    );

    // Now secrets.bin exists, remove the key file -> put gives Locked and does not recreate key.
    fs::remove_file(&existing_key).unwrap();
    assert_eq!(
        with_existing
            .put("site/b", Secret("x".into()))
            .await
            .unwrap_err(),
        SecretError::Locked
    );
    assert!(!existing_key.exists());
}

// AC3: key file inside home or in a subfolder of home gives Denied and writes nothing.
#[tokio::test]
async fn key_file_inside_home_or_subfolder_is_denied() {
    let home = tempfile::tempdir().unwrap();
    let sub = home.path().join("nested");
    fs::create_dir(&sub).unwrap();

    let bad_paths = [
        home.path().join("secrets.key"),
        sub.join("secrets.key"),
        home.path().join("nonexistent_sub").join("secrets.key"),
        home.path().join("nested").join("..").join("secrets.key"),
    ];

    for key_path in &bad_paths {
        let vault = KeyFileVault::new(home.path(), key_path);
        assert_eq!(vault.open("site/a").await.unwrap_err(), SecretError::Denied);
        assert_eq!(
            vault.put("site/a", Secret("v".into())).await.unwrap_err(),
            SecretError::Denied
        );
        assert_eq!(
            vault.remove("site/a").await.unwrap_err(),
            SecretError::Denied
        );
        assert!(!key_path.exists());
        assert!(!home.path().join(DATA_FILE).exists());
    }
}

// AC3: 16 concurrent put calls on one vault all succeed and leave no secrets.bin.tmp.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_puts_are_serialised_and_leave_no_temp_file() {
    let home = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let vault = KeyFileVault::new(home.path(), &keys.path().join("vault.key"));

    let mut set = JoinSet::new();
    for i in 0..16 {
        let v = vault.clone();
        set.spawn(async move {
            let name = format!("site/host-{i:02}");
            let value = format!("val-{i:02}");
            let returned = v.put(&name, Secret(value)).await.unwrap();
            assert_eq!(returned, name);
        });
    }
    while let Some(res) = set.join_next().await {
        res.unwrap();
    }

    for i in 0..16 {
        let name = format!("site/host-{i:02}");
        let expected = format!("val-{i:02}");
        assert_eq!(vault.open(&name).await.unwrap().0, expected);
    }
    assert!(!home.path().join("secrets.bin.tmp").exists());
}

// AC4: Debug text of vault and every error text never contain the password, key, or entry name.
#[tokio::test]
async fn debug_and_errors_never_leak_password_key_or_name() {
    let home = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let key_path = keys.path().join("vault.key");
    let vault = KeyFileVault::new(home.path(), &key_path);

    let name = "site/lms.hust.edu.vn";
    let password = "Passw0rd!x1";
    vault.put(name, Secret(password.into())).await.unwrap();
    let key_hex = fs::read_to_string(&key_path).unwrap();

    let mut texts = vec![format!("{vault:?}")];
    // Missing error
    let missing_err = vault.open("site/other").await.unwrap_err();
    texts.push(format!("{missing_err:?}"));
    // Locked error
    fs::remove_file(&key_path).unwrap();
    let locked_err = vault.open(name).await.unwrap_err();
    texts.push(format!("{locked_err:?}"));
    // Denied error
    fs::write(&key_path, random_hex_key()).unwrap();
    let denied_err = vault.open(name).await.unwrap_err();
    texts.push(format!("{denied_err:?}"));

    for text in texts {
        for forbidden in [password, key_hex.as_str(), name] {
            assert!(!text.contains(forbidden), "leaked {forbidden} in {text}");
        }
    }
}
