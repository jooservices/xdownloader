//! Sessions and the sign-in that opens them.
//!
//! [`Accounts`] is what the routes and the guard share: the database, the clock, the wrong tries
//! and the source of start codes.

use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::broadcast;

use sha2::{Digest, Sha256};
use xd_api_kit::{Actor, Role, Via};
use xd_core::control::{Failure, Secret};
use xd_store_kit::{Pool, StoreError};

use crate::domain::password;
use crate::domain::role::{self, LOCAL};
use crate::domain::setup::remote_sign_in;
use crate::domain::throttle::Throttle;
use crate::store;

/// The seconds since 1970. Tests move it.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Where start codes come from. The engine makes them; a code works once and for 30 seconds.
pub trait StartCodes: Send + Sync {
    /// Spends the code. It is true when the code was made here and is still good.
    fn redeem(&self, code: &str) -> bool;
}

/// Why a request of this module is not done.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// A wrong name, password, code or session; the same answer for each.
    Wrong,
    /// Too many wrong tries: wait this many seconds.
    Wait(i64),
    /// The new password is too weak.
    Weak,
    /// The hash of a password could not be made.
    Hash(String),
    /// A key that is not known or no longer there.
    NoKey,
    /// What a session does, a key does not: it has no session.
    Denied,
    /// A client that is not well described.
    Invalid,
    /// There is no client with this id.
    Missing,
    /// The store failed.
    Store(StoreError),
}

impl From<StoreError> for Refused {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// The session of a request.
#[derive(Clone)]
pub struct Current {
    /// The user.
    pub user: String,
    /// The hash of the cookie.
    pub hash: [u8; 32],
}

/// What the sign-in, the guard and the routes share.
pub struct Accounts {
    pub(crate) pool: Pool,
    clock: Clock,
    codes: Arc<dyn StartCodes>,
    tries: Mutex<Throttle>,
    secure: bool,
    /// The id of every client that is deleted; the streams of its key listen.
    pub(crate) revoked: broadcast::Sender<String>,
}

/// How many deleted clients are kept for a stream that is slow to look; one that misses more ends.
const REVOKED: usize = 64;

/// 32 random bytes as lowercase hexadecimal characters.
fn token() -> String {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What the database keeps of a cookie.
#[must_use]
pub fn digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

fn system_clock() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

/// Hashing takes about a tenth of a second of processor: it runs outside the async threads.
async fn blocking<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(job)
        .await
        .expect("hashing does not panic")
}

impl Accounts {
    /// Accounts in `pool` (its tables are made by [`crate::prepare`]) with start codes from `codes`.
    #[must_use]
    pub fn new(pool: Pool, codes: Arc<dyn StartCodes>) -> Self {
        Self {
            pool,
            clock: Arc::new(system_clock),
            codes,
            tries: Mutex::new(Throttle::default()),
            secure: false,
            revoked: broadcast::channel(REVOKED).0,
        }
    }

    /// The same accounts with another clock.
    #[must_use]
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    /// The same accounts for an engine that is served over HTTPS: the cookie gets `Secure`.
    #[must_use]
    pub const fn over_https(mut self) -> Self {
        self.secure = true;
        self
    }

    /// Does the cookie need `Secure`?
    pub(crate) const fn secure(&self) -> bool {
        self.secure
    }

    pub(crate) fn now(&self) -> i64 {
        (self.clock)()
    }

    fn tries(&self) -> std::sync::MutexGuard<'_, Throttle> {
        self.tries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn check(&self, keys: &[String]) -> Result<(), Refused> {
        match self.tries().wait(keys, self.now()) {
            Some(seconds) => Err(Refused::Wait(seconds)),
            None => Ok(()),
        }
    }

    /// Opens a session of `user`; the answer is the cookie.
    async fn open(&self, user: &str) -> Result<String, Refused> {
        let cookie = token();
        store::open(&self.pool, digest(&cookie), user.to_string(), self.now()).await?;
        Ok(cookie)
    }

    /// Signs in with a name and a password; the answer is the cookie of the new session.
    ///
    /// A name that does not exist is as slow and as wrong as a wrong password, and its tries count
    /// the same. A user who set no password can sign in only from this computer; that refusal does
    /// not count as a wrong try.
    pub async fn sign_in(
        &self,
        name: &str,
        password: Secret,
        from: Option<IpAddr>,
    ) -> Result<String, Refused> {
        let keys = keys(name, from);
        self.check(&keys)?;
        let found = store::user_by_name(&self.pool, name.to_string()).await?;
        let (id, hash, remote) = match found {
            Some(user) => (Some(user.id), user.hash, user.remote),
            None => (None, password::unknown().to_string(), true),
        };
        let matched = blocking(move || password::verify(&hash, &password)).await;
        if let Some(id) = id.filter(|_| matched) {
            if !remote_sign_in(remote, from) {
                return Err(Refused::Wrong);
            }
            self.tries().right(&keys[0]);
            return self.open(&id).await;
        }
        self.tries().wrong(&keys, self.now());
        Err(Refused::Wrong)
    }

    /// Signs in with a start code of the engine: the session is the one of the local user.
    pub async fn start(&self, code: &str) -> Result<String, Refused> {
        if self.codes.redeem(code) {
            self.open(LOCAL).await
        } else {
            Err(Refused::Wrong)
        }
    }

    /// The session of this cookie and who it is for, when it is open.
    pub async fn current(&self, cookie: &str) -> Result<Option<(Actor, Current)>, StoreError> {
        let hash = digest(cookie);
        let found = store::find(&self.pool, hash, self.now()).await?;
        Ok(found.and_then(|(user, stored)| {
            let role: Role = role::of(stored.as_deref(), &user)?;
            let actor = Actor {
                user: user.clone(),
                role,
                via: Via::Web,
            };
            Some((actor, Current { user, hash }))
        }))
    }

    /// Ends a session.
    pub async fn close(&self, current: &Current) -> Result<(), StoreError> {
        store::close(&self.pool, current.hash).await
    }

    /// True while no user exists and first-run setup is needed.
    ///
    /// # Errors
    /// The error of the store.
    pub async fn needs_setup(&self) -> Result<bool, StoreError> {
        Ok(!store::has_users(&self.pool).await?)
    }

    /// Changes the password of the user of `current` and ends the other sessions of the user.
    ///
    /// A wrong old password counts as a wrong try of the user.
    pub async fn change_password(
        &self,
        current: &Current,
        old: Secret,
        new: Secret,
    ) -> Result<(), Refused> {
        let keys = vec![format!("user:{}", current.user)];
        self.check(&keys)?;
        let user = store::user_by_id(&self.pool, current.user.clone()).await?;
        let hash = user.map_or_else(|| password::unknown().to_string(), |user| user.hash);
        let known = old.clone();
        if !blocking(move || password::verify(&hash, &known)).await {
            self.tries().wrong(&keys, self.now());
            return Err(Refused::Wrong);
        }
        self.tries().right(&keys[0]);
        if password::weak(&new.0, &old.0) {
            return Err(Refused::Weak);
        }
        let made = hashed(new, password::hash).await?;
        store::change_password(&self.pool, current.user.clone(), made, current.hash).await?;
        Ok(())
    }
}

/// The hash of a new password, made by `make` outside the async threads.
async fn hashed(
    password: Secret,
    make: fn(&Secret) -> Result<String, Failure>,
) -> Result<String, Refused> {
    blocking(move || make(&password))
        .await
        .map_err(|failure| Refused::Hash(failure.code))
}

/// The keys of the wrong tries of a sign-in: the name first, then the address when it is known.
fn keys(name: &str, from: Option<IpAddr>) -> Vec<String> {
    let name: String = name.chars().take(128).collect();
    let mut keys = vec![format!("name:{}", name.to_lowercase())];
    keys.extend(from.map(|address| format!("address:{address}")));
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_hash_that_cannot_be_made_names_its_code() {
        let broken = |_: &Secret| Err(Failure::new("store.failed"));
        let refused = hashed(Secret("x".to_string()), broken).await;
        assert_eq!(refused, Err(Refused::Hash("store.failed".to_string())));
    }

    #[tokio::test]
    async fn a_hash_that_is_made_is_given_back() {
        let made = hashed(Secret("x".to_string()), |_| Ok("hash".to_string())).await;
        assert_eq!(made, Ok("hash".to_string()));
    }
}
