//! Candidate B: `libgssapi` 0.11.0 (system MIT Kerberos / GSS). Modes:
//!   kerberos       credentials from the ticket cache (kinit), like a logged-in user (single sign-on)
//!   kerberos-pass  password given to GSS (gss_acquire_cred_with_password)
//!   ntlm           the GSS mechanism NTLMSSP (package gss-ntlmssp) with a password
use e3_9_5_trial::*;
use libgssapi::context::{ClientCtx, CtxFlags, SecurityContext};
use libgssapi::credential::{Cred, CredUsage};
use libgssapi::name::Name;
use libgssapi::oid::{GSS_MECH_KRB5, GSS_NT_HOSTBASED_SERVICE, GSS_NT_USER_NAME, Oid, OidSet};

/// 1.3.6.1.4.1.311.2.2.10 (NTLMSSP), BER without tag and length
static GSS_MECH_NTLMSSP: Oid<'static> = Oid::from_slice(b"\x2b\x06\x01\x04\x01\x82\x37\x02\x02\x0a");

struct A { ctx: ClientCtx }
impl Authenticator for A {
    fn step(&mut self, t: Option<&[u8]>) -> Result<Option<Vec<u8>>, String> {
        self.ctx.step(t, None).map(|o| o.map(|b| b.to_vec())).map_err(|e| e.to_string())
    }
    fn complete(&self) -> bool { self.ctx.is_complete() }
}

fn build(a: &Args) -> Result<A, String> {
    let e = |x: libgssapi::error::Error| x.to_string();
    let realm = std::env::var("XDL_REALM").unwrap_or_else(|_| "XDL.TEST".into());
    let svc = Name::new(format!("HTTP@{}", a.host).as_bytes(), Some(GSS_NT_HOSTBASED_SERVICE.clone())).map_err(e)?;
    let (mech, mech_oid) = match a.mode.as_str() { "ntlm" => (GSS_MECH_NTLMSSP.clone(), "ntlm"), _ => (GSS_MECH_KRB5.clone(), "krb5") };
    let mechs = OidSet::singleton(mech.clone()).map_err(e)?;
    let cred = if a.mode == "kerberos" {
        Cred::acquire(None, None, CredUsage::Initiate, Some(&mechs)).map_err(e)?
    } else {
        let who = if mech_oid == "ntlm" { a.user.clone() } else { format!("{}@{realm}", a.user) };
        let who = Name::new(who.as_bytes(), Some(GSS_NT_USER_NAME.clone())).map_err(e)?;
        Cred::acquire_with_password(Some(&who), &a.pass, None, CredUsage::Initiate, Some(&mechs)).map_err(e)?
    };
    let target = if mech_oid == "krb5" { svc.canonicalize(Some(GSS_MECH_KRB5.clone())).map_err(e)? } else { svc };
    Ok(A { ctx: ClientCtx::new(Some(cred), target, CtxFlags::GSS_C_MUTUAL_FLAG, Some(mech)) })
}

fn main() {
    let a = args();
    let scheme = if a.mode == "ntlm" { "NTLM" } else { "Negotiate" };
    let r = build(&a).and_then(|mut au| {
        let mut c = Conn::open(&a.host, a.port).map_err(|e| e.to_string())?;
        http_auth(&mut c, scheme, &a.path, &mut au)
    });
    std::process::exit(report("libgssapi 0.11.0", &a.mode, r));
}
