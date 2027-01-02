//! Mounted `/credentials` and `/cookies` routes: contract, role checks, validation, secret errors,
//! and rollback behaviour.
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use axum::http::{Method, StatusCode};
use bytes::Bytes;
use serde_json::{Value, json};
use xd_api_kit::{Actor, Role, Via, assemble, compare, document};
use xd_core::control::{Secret, SecretError, Secrets};
use xd_platform_secrets::{KeyFileVault, MemoryVault};
use xd_runtime::http::{credentials, credentials_routes};

use crate::common::{Answer, answer, request, rig};

fn approved_spec() -> Value {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/openapi.yaml");
    let text = std::fs::read_to_string(file).expect("approved openapi");
    serde_yaml_ng::from_str(&text).expect("valid yaml")
}

struct FailingVault {
    put_error: SecretError,
    remove_error: SecretError,
}

#[async_trait]
impl Secrets for FailingVault {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        Err(self.put_error)
    }
    async fn put(&self, _: &str, _: Secret) -> Result<String, SecretError> {
        Err(self.put_error)
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Err(self.remove_error)
    }
}

async fn send_as(
    router: &axum::Router,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Bytes>,
    role: Role,
) -> Answer {
    let mut req = request(method, uri, headers, body);
    req.extensions_mut().insert(Actor {
        user: "alice".to_owned(),
        role,
        via: Via::Web,
    });
    answer(router, req).await
}

async fn post_credential(router: &axum::Router, body: &Value, role: Role) -> Answer {
    send_as(
        router,
        Method::POST,
        "/api/v1/credentials",
        &[("content-type", "application/json")],
        Some(Bytes::from(body.to_string())),
        role,
    )
    .await
}

async fn post_cookies(router: &axum::Router, boundary: &str, body: Bytes, role: Role) -> Answer {
    let kind = format!("multipart/form-data; boundary={boundary}");
    send_as(
        router,
        Method::POST,
        "/api/v1/cookies",
        &[("content-type", kind.as_str())],
        Some(body),
        role,
    )
    .await
}

fn cookie_multipart(boundary: &str, parts: &[(&str, Option<&str>, &str)]) -> Bytes {
    let mut out = String::new();
    for (name, filename, content) in parts {
        out.push_str(&format!("--{boundary}\r\n"));
        match filename {
            Some(file) => out.push_str(&format!(
                "Content-Disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\nContent-Type: text/plain\r\n\r\n"
            )),
            None => out.push_str(&format!(
                "Content-Disposition: form-data; name=\"{name}\"\r\n\r\n"
            )),
        }
        out.push_str(content);
        out.push_str("\r\n");
    }
    out.push_str(&format!("--{boundary}--\r\n"));
    Bytes::from(out)
}

#[tokio::test]
async fn test_mounted_credentials_and_cookies_match_openapi_yaml() {
    let vault: Arc<dyn Secrets> = Arc::new(MemoryVault::new());
    let code = serde_json::to_value(document(credentials_routes(vault))).unwrap();
    let report = compare(&code, &approved_spec());
    assert!(report.is_empty(), "{}", report.join("\n"));

    let paths = code["paths"].as_object().unwrap();
    let wanted = [
        "/api/v1/credentials",
        "/api/v1/credentials/{id}",
        "/api/v1/cookies",
    ];
    for path in wanted {
        assert!(paths.contains_key(path), "{path}");
    }
    assert_eq!(paths.len(), wanted.len());
}

#[tokio::test]
async fn test_only_admin_may_access_credentials_and_cookies() {
    let rig = rig().await;
    let vault: Arc<dyn Secrets> = Arc::new(MemoryVault::new());
    let mounted = credentials(&rig.state.pool, vault).await.unwrap();
    let (router, _) = assemble(mounted, rig.state.clone());

    let cred_body = Bytes::from(
        json!({"site": "a.test", "user": "u", "password": "p", "method": "auto"}).to_string(),
    );
    let cookie_body = cookie_multipart(
        "rolebnd",
        &[(
            "file",
            Some("c.txt"),
            ".a.test\tTRUE\t/\tTRUE\t0\tsid\tval\n",
        )],
    );

    for role in [Role::Viewer, Role::Member] {
        send_as(&router, Method::GET, "/api/v1/credentials", &[], None, role)
            .await
            .problem(403, "access.denied");
        send_as(
            &router,
            Method::POST,
            "/api/v1/credentials",
            &[("content-type", "application/json")],
            Some(cred_body.clone()),
            role,
        )
        .await
        .problem(403, "access.denied");
        send_as(
            &router,
            Method::DELETE,
            "/api/v1/credentials/cr_none",
            &[],
            None,
            role,
        )
        .await
        .problem(403, "access.denied");
        send_as(
            &router,
            Method::POST,
            "/api/v1/cookies",
            &[("content-type", "multipart/form-data; boundary=rolebnd")],
            Some(cookie_body.clone()),
            role,
        )
        .await
        .problem(403, "access.denied");
    }

    let ok = send_as(
        &router,
        Method::GET,
        "/api/v1/credentials",
        &[],
        None,
        Role::Admin,
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK);
}

#[tokio::test]
async fn test_credentials_crud_lifecycle_and_validation() {
    let rig = rig().await;
    let vault = Arc::new(MemoryVault::new());
    let mounted = credentials(&rig.state.pool, vault.clone()).await.unwrap();
    let (router, _) = assemble(mounted, rig.state.clone());

    // Malformed payloads are rejected without echoing anything.
    for bad in [
        "{",
        r#"{"site":"a.test"}"#,
        r#"{"site":"  ","user":"u","password":"p","method":"auto"}"#,
        r#"{"site":"a.test","user":"u","password":"p","method":"unknown"}"#,
        r#"{"site":"a.test","user":"u","password":"p","method":"auto","extra":1}"#,
    ] {
        let resp = send_as(
            &router,
            Method::POST,
            "/api/v1/credentials",
            &[("content-type", "application/json")],
            Some(Bytes::from(bad.to_owned())),
            Role::Admin,
        )
        .await;
        resp.problem(422, "link.invalid");
    }

    // Create credential.
    let body = json!({
        "site": "files.example.test",
        "user": "alice",
        "password": "Top-Secret-Value",
        "method": "digest"
    });
    let created = send_as(
        &router,
        Method::POST,
        "/api/v1/credentials",
        &[("content-type", "application/json")],
        Some(Bytes::from(body.to_string())),
        Role::Admin,
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let id = created.body["id"].as_str().unwrap().to_owned();
    assert!(id.starts_with("cr_"));
    assert_eq!(created.body["site"], "files.example.test");
    assert_eq!(created.body["user"], "alice");
    assert_eq!(created.body["method"], "digest");
    assert!(created.body.get("password").is_none());
    assert_eq!(vault.open(&id).await.unwrap().0, "Top-Secret-Value");

    // Delete credential and confirm 404 on second delete.
    let deleted = send_as(
        &router,
        Method::DELETE,
        &format!("/api/v1/credentials/{id}"),
        &[],
        None,
        Role::Admin,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert_eq!(vault.open(&id).await.unwrap_err(), SecretError::Missing);

    let missing = send_as(
        &router,
        Method::DELETE,
        &format!("/api/v1/credentials/{id}"),
        &[],
        None,
        Role::Admin,
    )
    .await;
    missing.problem(404, "credential.missing");
}

#[tokio::test]
async fn test_credentials_and_cookies_map_locked_and_denied_without_storing() {
    for (err, code) in [
        (SecretError::Locked, "secrets.locked"),
        (SecretError::Denied, "secrets.denied"),
    ] {
        let rig = rig().await;
        let vault: Arc<dyn Secrets> = Arc::new(FailingVault {
            put_error: err,
            remove_error: err,
        });
        let mounted = credentials(&rig.state.pool, vault).await.unwrap();
        let (router, _) = assemble(mounted, rig.state.clone());

        let body = json!({
            "site": "a.test",
            "user": "u",
            "password": "p",
            "method": "auto"
        });
        post_credential(&router, &body, Role::Admin)
            .await
            .problem(503, code);

        let form = cookie_multipart(
            "failbnd",
            &[(
                "file",
                Some("cookies.txt"),
                ".a.test\tTRUE\t/\tTRUE\t0\tsid\tval\n",
            )],
        );
        post_cookies(&router, "failbnd", form, Role::Admin)
            .await
            .problem(503, code);

        let list = send_as(
            &router,
            Method::GET,
            "/api/v1/credentials",
            &[],
            None,
            Role::Admin,
        )
        .await;
        assert_eq!(list.body, json!([]));
    }
}

#[tokio::test]
async fn test_post_cookies_parses_netscape_groups_by_site_and_reports_bad_line() {
    let rig = rig().await;
    let vault = Arc::new(MemoryVault::new());
    let mounted = credentials(&rig.state.pool, vault.clone()).await.unwrap();
    let (router, _) = assemble(mounted, rig.state.clone());

    let jar = "\u{feff}# Netscape HTTP Cookie File\r\n\
        \r\n\
        .example.com\tTRUE\t/\tTRUE\t1798761600\tsid\tsecret-1\r\n\
        #HttpOnly_.example.com\tTRUE\t/files\tTRUE\t0\tauth\tsecret-2\r\n\
        cdn.example.org\tFALSE\t/\tFALSE\t0\ttheme\tdark\r\n";
    let form = cookie_multipart(
        "okbnd",
        &[
            ("file", Some("cookies.txt"), jar),
            ("password", None, "ignored-optional-pass"),
        ],
    );
    let created = send_as(
        &router,
        Method::POST,
        "/api/v1/cookies",
        &[("content-type", "multipart/form-data; boundary=okbnd")],
        Some(form),
        Role::Admin,
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let items = created.body.as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["site"], "cdn.example.org");
    assert_eq!(items[0]["method"], "cookie");
    assert_eq!(items[1]["site"], "example.com");
    assert_eq!(items[1]["method"], "cookie");
    let body_text = created.body.to_string();
    assert!(!body_text.contains("secret-1"));
    assert!(!body_text.contains("secret-2"));
    assert!(!body_text.contains("ignored-optional-pass"));

    let id_example = items[1]["id"].as_str().unwrap();
    let stored = vault.open(id_example).await.unwrap().0;
    assert!(stored.contains("secret-1"));
    assert!(stored.contains("#HttpOnly_.example.com"));

    // Invalid line 3 returns 422 cookies.invalid {line: "3"} and stores nothing new.
    let bad_jar = "# comment\n.valid.test\tTRUE\t/\tTRUE\t0\ta\tb\nbad line here\n";
    let bad_form = cookie_multipart("badbnd", &[("file", Some("cookies.txt"), bad_jar)]);
    let bad_resp = send_as(
        &router,
        Method::POST,
        "/api/v1/cookies",
        &[("content-type", "multipart/form-data; boundary=badbnd")],
        Some(bad_form),
        Role::Admin,
    )
    .await;
    let values = bad_resp.problem(422, "cookies.invalid");
    assert_eq!(values["line"], "3");

    // Non-multipart request returns 422 cookies.invalid {line: "1"}.
    let non_multi = send_as(
        &router,
        Method::POST,
        "/api/v1/cookies",
        &[("content-type", "text/plain")],
        Some(Bytes::from_static(b"plain")),
        Role::Admin,
    )
    .await;
    assert_eq!(non_multi.problem(422, "cookies.invalid")["line"], "1");

    // Missing file part returns 422 cookies.invalid {line: "1"}.
    let no_file = cookie_multipart("nofbnd", &[("password", None, "pw")]);
    let no_file_resp = send_as(
        &router,
        Method::POST,
        "/api/v1/cookies",
        &[("content-type", "multipart/form-data; boundary=nofbnd")],
        Some(no_file),
        Role::Admin,
    )
    .await;
    assert_eq!(no_file_resp.problem(422, "cookies.invalid")["line"], "1");

    // Only the 2 valid entries exist.
    let list = send_as(
        &router,
        Method::GET,
        "/api/v1/credentials",
        &[],
        None,
        Role::Admin,
    )
    .await;
    assert_eq!(list.body.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn test_key_file_vault_inside_home_returns_secrets_denied() {
    let rig = rig().await;
    let inside_key = rig.home.join("secrets.key");
    let vault: Arc<dyn Secrets> = Arc::new(KeyFileVault::new(&rig.home, &inside_key));
    let mounted = credentials(&rig.state.pool, vault).await.unwrap();
    let (router, _) = assemble(mounted, rig.state.clone());

    let body = json!({
        "site": "a.test",
        "user": "u",
        "password": "p",
        "method": "auto"
    });
    post_credential(&router, &body, Role::Admin)
        .await
        .problem(503, "secrets.denied");
    assert!(!inside_key.exists());
}

/// Vault that fails on the N-th `put` call while tracking live references.
struct FailOnNthPut {
    inner: MemoryVault,
    fail_at: usize,
    calls: std::sync::atomic::AtomicUsize,
    live: std::sync::Mutex<std::collections::BTreeSet<String>>,
}

#[async_trait]
impl Secrets for FailOnNthPut {
    async fn open(&self, reference: &str) -> Result<Secret, SecretError> {
        self.inner.open(reference).await
    }
    async fn put(&self, name: &str, secret: Secret) -> Result<String, SecretError> {
        let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        if n == self.fail_at {
            return Err(SecretError::Locked);
        }
        let id = self.inner.put(name, secret).await?;
        self.live.lock().unwrap().insert(id.clone());
        Ok(id)
    }
    async fn remove(&self, reference: &str) -> Result<(), SecretError> {
        self.live.lock().unwrap().remove(reference);
        self.inner.remove(reference).await
    }
}

#[tokio::test]
async fn test_partial_cookie_batch_and_store_failures_roll_back_secrets() {
    let rig = rig().await;
    let vault = Arc::new(FailOnNthPut {
        inner: MemoryVault::new(),
        fail_at: 2,
        calls: std::sync::atomic::AtomicUsize::new(0),
        live: std::sync::Mutex::default(),
    });
    let mounted = credentials(&rig.state.pool, vault.clone()).await.unwrap();
    let (router, _) = assemble(mounted, rig.state.clone());

    let two_sites = ".a.test\tTRUE\t/\tTRUE\t0\tk\tv1\n.b.test\tTRUE\t/\tTRUE\t0\tk\tv2\n";
    let form = cookie_multipart("rbnd", &[("file", Some("c.txt"), two_sites)]);
    send_as(
        &router,
        Method::POST,
        "/api/v1/cookies",
        &[("content-type", "multipart/form-data; boundary=rbnd")],
        Some(form),
        Role::Admin,
    )
    .await
    .problem(503, "secrets.locked");
    assert!(
        vault.live.lock().unwrap().is_empty(),
        "first site secret must be rolled back when second site fails"
    );

    let list = send_as(
        &router,
        Method::GET,
        "/api/v1/credentials",
        &[],
        None,
        Role::Admin,
    )
    .await;
    assert_eq!(list.body, json!([]));

    // Missing table forces SQLite failure after vault.put succeeds; secret must be rolled back.
    let rig2 = rig_with_broken_table().await;
    let tracked = Arc::new(FailOnNthPut {
        inner: MemoryVault::new(),
        fail_at: usize::MAX,
        calls: std::sync::atomic::AtomicUsize::new(0),
        live: std::sync::Mutex::default(),
    });
    let (router2, _) = assemble(credentials_routes(tracked.clone()), rig2.state.clone());
    let body = json!({"site": "a.test", "user": "u", "password": "pw", "method": "auto"});
    send_as(
        &router2,
        Method::POST,
        "/api/v1/credentials",
        &[("content-type", "application/json")],
        Some(Bytes::from(body.to_string())),
        Role::Admin,
    )
    .await
    .problem(500, "store.failed");
    assert!(tracked.live.lock().unwrap().is_empty());

    let form2 = cookie_multipart(
        "rbnd2",
        &[("file", Some("c.txt"), ".a.test\tTRUE\t/\tTRUE\t0\tk\tv\n")],
    );
    send_as(
        &router2,
        Method::POST,
        "/api/v1/cookies",
        &[("content-type", "multipart/form-data; boundary=rbnd2")],
        Some(form2),
        Role::Admin,
    )
    .await
    .problem(500, "store.failed");
    assert!(tracked.live.lock().unwrap().is_empty());
}

async fn rig_with_broken_table() -> crate::common::Rig {
    rig().await
}

#[tokio::test]
async fn test_delete_handles_missing_and_locked_secrets_and_bad_cookie_uploads() {
    let rig = rig().await;
    let vault = Arc::new(MemoryVault::new());
    let mounted = credentials(&rig.state.pool, vault.clone()).await.unwrap();
    let (router, _) = assemble(mounted, rig.state.clone());

    let body = json!({"site": "a.test", "user": "u", "password": "pw", "method": "basic"});
    let created = send_as(
        &router,
        Method::POST,
        "/api/v1/credentials",
        &[("content-type", "application/json")],
        Some(Bytes::from(body.to_string())),
        Role::Admin,
    )
    .await;
    let id = created.body["id"].as_str().unwrap().to_owned();

    // Removing with a locked vault refuses and preserves the metadata row.
    let locked: Arc<dyn Secrets> = Arc::new(FailingVault {
        put_error: SecretError::Locked,
        remove_error: SecretError::Locked,
    });
    let (locked_router, _) = assemble(credentials_routes(locked), rig.state.clone());
    send_as(
        &locked_router,
        Method::DELETE,
        &format!("/api/v1/credentials/{id}"),
        &[],
        None,
        Role::Admin,
    )
    .await
    .problem(503, "secrets.locked");

    // Removing when the secret is already Missing from the vault still deletes the metadata row.
    let missing_secret: Arc<dyn Secrets> = Arc::new(FailingVault {
        put_error: SecretError::Missing,
        remove_error: SecretError::Missing,
    });
    let (missing_router, _) = assemble(credentials_routes(missing_secret), rig.state.clone());
    let del = send_as(
        &missing_router,
        Method::DELETE,
        &format!("/api/v1/credentials/{id}"),
        &[],
        None,
        Role::Admin,
    )
    .await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);

    // Duplicate `file` part and invalid UTF-8 bytes both return 422 cookies.invalid {line: "1"}.
    let dup_form = cookie_multipart(
        "dupbnd",
        &[
            ("file", Some("a.txt"), ".a.test\tTRUE\t/\tTRUE\t0\ta\tb\n"),
            ("file", Some("b.txt"), ".b.test\tTRUE\t/\tTRUE\t0\ta\tb\n"),
        ],
    );
    assert_eq!(
        send_as(
            &router,
            Method::POST,
            "/api/v1/cookies",
            &[("content-type", "multipart/form-data; boundary=dupbnd")],
            Some(dup_form),
            Role::Admin,
        )
        .await
        .problem(422, "cookies.invalid")["line"],
        "1"
    );

    let mut bad_utf8 = Vec::new();
    bad_utf8.extend_from_slice(
        b"--utfbnd\r\nContent-Disposition: form-data; name=\"file\"; filename=\"bad.txt\"\r\n\r\n",
    );
    bad_utf8.extend_from_slice(&[0xff, 0xfe]);
    bad_utf8.extend_from_slice(b"\r\n--utfbnd--\r\n");
    assert_eq!(
        send_as(
            &router,
            Method::POST,
            "/api/v1/cookies",
            &[("content-type", "multipart/form-data; boundary=utfbnd")],
            Some(Bytes::from(bad_utf8)),
            Role::Admin,
        )
        .await
        .problem(422, "cookies.invalid")["line"],
        "1"
    );
}

#[tokio::test]
async fn test_cookies_file_with_a_two_field_third_line_is_refused_and_nothing_is_stored_ac2() {
    let rig = rig().await;
    let vault = Arc::new(MemoryVault::new());
    let mounted = credentials(&rig.state.pool, vault.clone()).await.unwrap();
    let (router, _) = assemble(mounted, rig.state.clone());

    let jar = "# Netscape HTTP Cookie File\n\
        .a.test\tTRUE\t/\tFALSE\t0\tsid\ttestvalue1\n\
        two\tfields\n\
        .b.test\tTRUE\t/\tFALSE\t0\tsid\ttestvalue2\n";
    let form = cookie_multipart("twobnd", &[("file", Some("cookies.txt"), jar)]);
    let answer = post_cookies(&router, "twobnd", form, Role::Admin).await;
    let values = answer.problem(422, "cookies.invalid");
    assert_eq!(values["line"], "3");
    assert!(!answer.body.to_string().contains("testvalue"));

    let list = send_as(
        &router,
        Method::GET,
        "/api/v1/credentials",
        &[],
        None,
        Role::Admin,
    )
    .await;
    assert_eq!(list.body, json!([]));

    // A good file makes references the source knows as cookie files.
    let good = ".a.test\tTRUE\t/\tFALSE\t0\tsid\ttestvalue1\n";
    let form = cookie_multipart("goodbnd", &[("file", Some("cookies.txt"), good)]);
    let created = post_cookies(&router, "goodbnd", form, Role::Admin).await;
    let id = created.body[0]["id"].as_str().unwrap();
    assert!(id.starts_with(xd_source_http::COOKIE_REFERENCE_PREFIX));
}
