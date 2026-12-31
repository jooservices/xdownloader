//! The key of this computer and the guard in front of every route.
//!
//! A web page in the browser can reach 127.0.0.1, so a request is answered only when it names a
//! local host, comes from no page or from a known one, and carries the key of this computer (as
//! `Bearer`) or the cookie that a start code bought, or the cookie of a person who signed in. The three checks come in this order; the answer
//! to the first that fails is the answer to the request, and no route has run.
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, COOKIE, HOST, ORIGIN};
use axum::http::uri::Authority;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use tokio::time::Instant;
use xd_api_kit::Problem;
use xd_feature_access::Accounts;

use super::start_code::{self, SESSION};

/// The file in the home folder that holds the key.
const KEY_FILE: &str = "engine.key";
/// 32 random bytes: 64 characters.
const KEY_BYTES: usize = 32;
/// The cookie of a session holds 32 random bytes as well.
const SESSION_BYTES: usize = 32;
/// Routes that need no key. The host and the origin are still checked.
/// The route that signs a person in; the module of access judges it, not the key.
const SIGN_IN: &str = "/api/v1/sessions";
const OPEN: [&str; 2] = ["/api/v1/health", start_code::PATH];
/// What the `Host` of a request may name, without the port.
const LOCAL_HOSTS: [&str; 3] = ["127.0.0.1", "[::1]", "localhost"];
/// The schemes of the origins of an extension: Chrome and Edge, Firefox.
const EXTENSION_SCHEMES: [&str; 2] = ["chrome-extension", "moz-extension"];

/// The key of this computer: 64 hexadecimal characters in `engine.key`.
///
/// It is shown nowhere: not in a log, not in a message of an error.
pub struct LocalKey(pub String);

impl fmt::Debug for LocalKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LocalKey(***)")
    }
}

/// What the guard knows: the key, the port, and the secrets that the engine hands out.
pub struct Access {
    /// The key of this computer.
    pub key: LocalKey,
    /// The port of the engine on 127.0.0.1; the own address is `http://127.0.0.1:<port>`.
    pub port: u16,
    /// The start codes that were made and not yet used, with the time each was made.
    pub codes: Mutex<BTreeMap<String, Instant>>,
    /// The cookies of the sessions that start codes opened. They are kept in memory only, so they
    /// end with the process.
    sessions: Mutex<Vec<String>>,
    /// The `Origin` of every extension that may call the engine; none until one is given.
    extensions: Vec<String>,
    /// The owner opened the engine to other devices: any single `Host` is accepted, and an `Origin` must
    /// be the address that the request was sent to. The key or a session is still needed.
    others: bool,
    /// The people who sign in with a name and a password; set once by [`Access::use_accounts`].
    accounts: OnceLock<Arc<Accounts>>,
    /// The engine is served over HTTPS: the cookies get `Secure`.
    https: bool,
}

/// What the guard decided about a request that passed the host and the origin.
enum Verdict {
    /// The key, an open route or a start-code session: the route may run.
    Open,
    /// A name and a password, or the cookie of a signed-in person: the module of access judges.
    Person(Arc<Accounts>),
}

// The key and the codes are secrets: only the port is shown.
impl fmt::Debug for Access {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Access")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl Access {
    /// The guard of the engine that listens on `port`. No extension may call it yet.
    #[must_use]
    pub const fn new(key: LocalKey, port: u16) -> Self {
        Self {
            key,
            port,
            codes: Mutex::new(BTreeMap::new()),
            sessions: Mutex::new(Vec::new()),
            extensions: Vec::new(),
            others: false,
            accounts: OnceLock::new(),
            https: false,
        }
    }

    /// For an engine that is served over HTTPS: every cookie it sets gets `Secure`.
    #[must_use]
    pub const fn over_https(mut self) -> Self {
        self.https = true;
        self
    }

    /// Whether the cookies get `Secure`.
    #[must_use]
    pub const fn is_https(&self) -> bool {
        self.https
    }

    /// Lets people sign in with a name and a password and opens the routes to their cookie. The
    /// first call counts; it is true when this one did.
    pub fn use_accounts(&self, accounts: Arc<Accounts>) -> bool {
        self.accounts.set(accounts).is_ok()
    }

    /// The accounts store wired into the guard, once [`Access::use_accounts`] has run.
    #[must_use]
    pub fn accounts(&self) -> Option<Arc<Accounts>> {
        self.accounts.get().cloned()
    }

    /// For a staging run on an address that other devices can reach, which the owner allowed: the
    /// `Host` need no longer be a local name, because it is the name of this computer on
    /// the network. The key or the cookie of a session stays the only way in.
    #[must_use]
    pub const fn open_to_others(mut self) -> Self {
        self.others = true;
        self
    }

    /// Lets the extension with this id call the engine, in Chrome, Edge and Firefox.
    #[must_use]
    pub fn with_extension(mut self, id: &str) -> Self {
        let origins = EXTENSION_SCHEMES.map(|scheme| format!("{scheme}://{id}"));
        self.extensions.extend(origins);
        self
    }

    /// Opens a session: its cookie, 32 random bytes as hex, is kept in memory from now on.
    pub(super) fn open_session(&self) -> String {
        let cookie = random_hex(SESSION_BYTES);
        held(&self.sessions).push(cookie.clone());
        cookie
    }

    /// The first failed check, as the answer to the request.
    fn judge(&self, request: &Request) -> Result<Verdict, Problem> {
        if !(self.known_host(request) && self.known_origin(request)) {
            return Err(Problem::new(StatusCode::FORBIDDEN, "access.origin"));
        }
        let headers = request.headers();
        if OPEN.contains(&request.uri().path())
            || self.has_key(headers)
            || self.has_session(headers)
        {
            return Ok(Verdict::Open);
        }
        let signing_in = request.method() == Method::POST && request.uri().path() == SIGN_IN;
        if let Some(accounts) = self.accounts.get()
            && (signing_in || cookies(headers).next().is_some())
        {
            return Ok(Verdict::Person(accounts.clone()));
        }
        Err(Problem::new(StatusCode::UNAUTHORIZED, "access.no_key"))
    }

    /// A local name; for an engine that the owner opened to others, any name, but exactly one.
    fn known_host(&self, request: &Request) -> bool {
        if self.others {
            sent_to(request.headers()).is_some()
        } else {
            local_host(request)
        }
    }

    /// No `Origin`, the own address, or the extension; every `Origin` of the request must be one.
    fn known_origin(&self, request: &Request) -> bool {
        let headers = request.headers();
        let own = format!("http://127.0.0.1:{}", self.port);
        let sent_to = self.others.then(|| sent_to(headers)).flatten();
        headers.get_all(ORIGIN).iter().all(|origin| {
            origin.to_str().is_ok_and(|text| {
                text == own
                    || sent_to.as_deref() == Some(text)
                    || self.extensions.iter().any(|known| known == text)
            })
        })
    }

    /// The key of this computer in `Authorization: Bearer`.
    fn has_key(&self, headers: &HeaderMap) -> bool {
        headers
            .get_all(AUTHORIZATION)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(bearer)
            .any(|token| same(token, &self.key.0))
    }

    /// The cookie of an open session.
    fn has_session(&self, headers: &HeaderMap) -> bool {
        let open = held(&self.sessions);
        cookies(headers).any(|cookie| open.iter().any(|session| same(session, cookie)))
    }
}

/// Writes the key of this computer into `engine.key` in the home folder and returns it. A file that
/// holds a key already keeps it, so the command line and the extension need not read it again.
/// A file that holds anything else gets a new key.
///
/// The file is made, and closed to everybody but the user, before the key is written into it:
/// on Unix its mode is 0600, on Windows its access list has one entry.
///
/// # Errors
/// What the system says when the file cannot be opened, closed to others or written.
///
/// # Panics
/// When the system gives no random bytes, which no engine can go on without.
pub fn write_key(home: &Path) -> io::Result<LocalKey> {
    let path = home.join(KEY_FILE);
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)?;
    owner_only(&path)?;
    if let Some(key) = parse(&fs::read(&path)?) {
        return Ok(key);
    }
    let key = LocalKey(random_hex(KEY_BYTES));
    fs::write(&path, &key.0)?;
    Ok(key)
}

/// The key that the text holds, without the white space around it; `None` when it is not one.
fn parse(bytes: &[u8]) -> Option<LocalKey> {
    let text = std::str::from_utf8(bytes).ok()?.trim();
    let whole = text.len() == KEY_BYTES * 2 && text.bytes().all(|b| b.is_ascii_hexdigit());
    whole.then(|| LocalKey(text.to_owned()))
}

/// `count` random bytes of the system, as lowercase hexadecimal characters.
///
/// # Panics
/// When the system gives no random bytes.
pub(super) fn random_hex(count: usize) -> String {
    let mut bytes = vec![0; count];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What a lock holds, also when another thread panicked while it held it: the data behind these
/// locks is whole between two statements.
pub(super) fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Closes the file to everybody but the user: mode 0600.
#[cfg(unix)]
fn owner_only(file: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(file, fs::Permissions::from_mode(0o600))
}

/// Closes the file to everybody but the user: the access list is cut to one entry, the user with
/// full control. Windows has no mode bits; `icacls` of the system does this, in two calls: the first
/// drops every entry that somebody gave the file itself, the second drops the entries it inherits
/// from its folder and gives the user full control. It is started directly with its arguments,
/// never through a shell, and each call has ten seconds.
#[cfg(windows)]
fn owner_only(file: &Path) -> io::Result<()> {
    let variable = |name: &str| {
        std::env::var(name).map_err(|_| io::Error::new(io::ErrorKind::NotFound, name.to_owned()))
    };
    let user = format!("{}\\{}", variable("USERDOMAIN")?, variable("USERNAME")?);
    let system = variable("SystemRoot")?;
    let program = Path::new(&system).join("System32").join("icacls.exe");
    let own = format!("{user}:F");
    for arguments in [vec!["/reset"], vec!["/inheritance:r", "/grant:r", &own]] {
        let mut command = std::process::Command::new(&program);
        command.arg(file).args(arguments);
        finish(command, std::time::Duration::from_secs(10))?;
    }
    Ok(())
}

/// Runs the program without input and output and waits for it at most `limit`.
#[cfg(windows)]
fn finish(mut command: std::process::Command, limit: std::time::Duration) -> io::Result<()> {
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let end = std::time::Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("icacls ended with {status}")))
            };
        }
        if std::time::Instant::now() >= end {
            child.kill()?;
            child.wait()?;
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "icacls took too long",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Equal, without stopping at the first difference, so the time of the answer does not tell how
/// much of a guess was right.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

/// The token of `Bearer <token>`; the scheme may be written in any case.
fn bearer(value: &str) -> Option<&str> {
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("Bearer")
        .then_some(token.trim())
}

/// The value of every cookie `xdl_session` of the request, in all of its `Cookie` headers.
fn cookies(headers: &HeaderMap) -> impl Iterator<Item = &str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter_map(|(name, value)| (name == SESSION).then_some(value))
}

/// Every host that the request names, in `Host` and in its target, is `127.0.0.1`, `[::1]` or
/// `localhost`, with any port; and it names one at least.
fn local_host(request: &Request) -> bool {
    let named = request
        .headers()
        .get_all(HOST)
        .iter()
        .map(|value| value.to_str().unwrap_or(""));
    let target = request.uri().authority().map(Authority::as_str);
    let hosts: Vec<&str> = named.chain(target).collect();
    !hosts.is_empty() && hosts.into_iter().all(is_local)
}

/// `http://` and the `Host` of the request, when it has exactly one.
fn sent_to(headers: &HeaderMap) -> Option<String> {
    let mut hosts = headers.get_all(HOST).iter();
    let host = hosts.next()?.to_str().ok()?;
    hosts.next().is_none().then(|| format!("http://{host}"))
}

fn is_local(host: &str) -> bool {
    !host.contains('@')
        && host.parse::<Authority>().is_ok_and(|authority| {
            let name = authority.host();
            LOCAL_HOSTS
                .iter()
                .any(|local| name.eq_ignore_ascii_case(local))
        })
}

/// The guard: refuses a request that does not come from this computer, or does not know its key,
/// before the route runs. `/api/v1/health` and the start route need no key.
pub async fn guard(State(access): State<Arc<Access>>, request: Request, next: Next) -> Response {
    match access.judge(&request) {
        Ok(Verdict::Open) => next.run(request).await,
        Ok(Verdict::Person(accounts)) => {
            // The module of access judges the cookie, or the sign-in, and puts the user and the role
            // of the session into the request.
            xd_feature_access::guard(State(accounts), request, next).await
        }
        Err(problem) => problem.into_response(),
    }
}

/// Puts the start route next to the routes of the engine, and the guard in front of all of them.
pub fn protect(router: Router, access: Arc<Access>) -> Router {
    router
        .merge(start_code::route(access.clone()))
        .layer(from_fn_with_state(access, guard))
}
