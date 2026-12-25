//! People who sign in, on the routes of the Downloads API behind the guard of the engine.
use std::sync::Arc;

use axum::Router;
use axum::http::Method;
use bytes::Bytes;
use serde_json::json;
use tempfile::TempDir;
use xd_feature_access::hash;
use xd_runtime::http::{Access, LocalKey, people, protect};

use xd_api_kit::Actor;

use crate::common::{Answer, answer, answer_raw, request, rig};

const HOST: &str = "127.0.0.1:17480";

struct People {
    router: Router,
    access: Arc<Access>,
    pool: xd_store_kit::Pool,
    _dir: TempDir,
}

async fn people_with(setup: impl FnOnce(Access) -> Access) -> People {
    let rig = rig().await;
    let access = Arc::new(setup(Access::new(LocalKey("1".repeat(64)), 17480)));
    let routes = people(&access, &rig.state.pool).await.unwrap();
    let (more, _) = xd_api_kit::assemble(vec![routes], rig.state.clone());
    let who = Router::new().route("/who", axum::routing::get(whoami));
    let router = protect(rig.router.clone().merge(more).merge(who), access.clone());
    People {
        router,
        access,
        pool: rig.state.pool.clone(),
        _dir: rig._dir,
    }
}

impl People {
    async fn user(&self, name: &str, password: &str, role: &str) {
        let hashed = hash(&xd_core::control::Secret(password.to_owned())).unwrap();
        let row = (name.to_owned(), role.to_owned());
        self.pool
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO access_user(id, name, password_hash, role) VALUES (?1, ?1, ?2, ?3)",
                    rusqlite::params![row.0, hashed, row.1],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn call(
        &self,
        method: Method,
        uri: &str,
        headers: &[(&str, &str)],
        body: Option<Bytes>,
    ) -> Answer {
        answer(&self.router, request(method, uri, headers, body)).await
    }

    async fn sign_in(&self, name: &str, password: &str) -> Answer {
        let body = json!({ "user": name, "password": password }).to_string();
        let headers = [("host", HOST)];
        let body = Some(Bytes::from(body));
        self.call(Method::POST, "/api/v1/sessions", &headers, body)
            .await
    }
}

fn cookie(answer: &Answer) -> String {
    answer
        .header("set-cookie")
        .split(';')
        .next()
        .unwrap()
        .into()
}

/// What a route sees of the person behind the request.
async fn whoami(actor: Actor) -> String {
    format!("{}:{:?}", actor.user, actor.role)
}

#[tokio::test]
async fn the_user_and_the_role_of_the_session_reach_the_routes() {
    let people = people_with(|access| access).await;
    people.user("vera", "correct horse battery", "viewer").await;
    people.user("max", "correct horse battery", "admin").await;
    for (name, seen) in [("vera", "vera:Viewer"), ("max", "max:Admin")] {
        let cookie = cookie(&people.sign_in(name, "correct horse battery").await);
        let headers = [("host", HOST), ("cookie", cookie.as_str())];
        let raw = answer_raw(&people.router, request(Method::GET, "/who", &headers, None)).await;
        assert_eq!(raw.body.unwrap(), seen);
    }
}

#[tokio::test]
async fn the_cookie_of_a_person_is_secure_when_the_engine_is_served_over_https() {
    let https = people_with(Access::over_https).await;
    assert!(https.access.is_https());
    https.user("ann", "correct horse battery", "member").await;
    let reply = https.sign_in("ann", "correct horse battery").await;
    assert!(
        reply.header("set-cookie").ends_with("; Secure"),
        "{}",
        reply.body
    );
    let plain = people_with(|access| access).await;
    plain.user("ann", "correct horse battery", "member").await;
    let reply = plain.sign_in("ann", "correct horse battery").await;
    assert!(!reply.header("set-cookie").contains("Secure"));
}

#[tokio::test]
async fn the_start_cookie_is_secure_over_https_too() {
    let https = people_with(Access::over_https).await;
    let code = https.access.issue_code();
    let reply = https
        .call(
            Method::GET,
            &format!("/start?code={code}"),
            &[("host", HOST)],
            None,
        )
        .await;
    assert!(reply.header("set-cookie").ends_with("; Secure"));
}

#[tokio::test]
async fn the_accounts_of_the_guard_are_set_once() {
    let people = people_with(|access| access).await;
    let second = xd_feature_access::Accounts::new(people.pool.clone(), Arc::new(Never));
    assert!(!people.access.use_accounts(Arc::new(second)));
}

struct Never;

impl xd_feature_access::StartCodes for Never {
    fn redeem(&self, _: &str) -> bool {
        false
    }
}
