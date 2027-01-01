//! Candidate C: `cross-krb5` 0.5.0 (wrapper: libgssapi on Unix, SSPI on Windows). Kerberos only; ticket from the cache.
use cross_krb5::{ClientCtx, InitiateFlags, PendingClientCtx, Step};
use e3_9_5_trial::*;

enum State { Start, Pending(PendingClientCtx), Done }
struct A { target: String, st: State, done: bool }
impl Authenticator for A {
    fn step(&mut self, t: Option<&[u8]>) -> Result<Option<Vec<u8>>, String> {
        match std::mem::replace(&mut self.st, State::Done) {
            State::Start => {
                let (p, tok) = ClientCtx::new(InitiateFlags::empty(), None, &self.target, None).map_err(|e| format!("{e:#}"))?;
                self.st = State::Pending(p);
                Ok(Some(tok.to_vec()))
            }
            State::Pending(p) => match p.step(t.ok_or("no server token")?).map_err(|e| format!("{e:#}"))? {
                Step::Finished((_ctx, tok)) => { self.done = true; Ok(tok.map(|t| t.to_vec())) }
                Step::Continue((p, tok)) => { self.st = State::Pending(p); Ok(Some(tok.to_vec())) }
            },
            State::Done => Ok(None),
        }
    }
    fn complete(&self) -> bool { self.done }
}

fn main() {
    let a = args();
    let mut au = A { target: format!("HTTP/{}", a.host), st: State::Start, done: false };
    let r = Conn::open(&a.host, a.port).map_err(|e| e.to_string()).and_then(|mut c| http_auth(&mut c, "Negotiate", &a.path, &mut au));
    std::process::exit(report("cross-krb5 0.5.0", &a.mode, r));
}
