//! Candidate A: `sspi` (Devolutions). Modes: ntlm, kerberos, negotiate.
use e3_9_5_trial::*;
use sspi::generator::NetworkRequest;
use sspi::network_client::{NetworkClient, NetworkProtocol};
use sspi::{
    AuthIdentity, BufferType, ClientRequestFlags, CredentialUse, DataRepresentation, Kerberos, KerberosConfig,
    Negotiate, NegotiateConfig, Ntlm, SecurityBuffer, SecurityStatus, Sspi, SspiImpl, Username,
};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// KDC over TCP (RFC 4120 section 7.2.2: 4 byte length + message; sspi hands us the framed bytes).
struct TcpKdc;
impl NetworkClient for TcpKdc {
    fn send(&self, req: &NetworkRequest) -> sspi::Result<Vec<u8>> {
        let err = |e: String| sspi::Error::new(sspi::ErrorKind::NoAuthenticatingAuthority, e);
        if req.protocol != NetworkProtocol::Tcp {
            return Err(err(format!("protocol {:?} not supported by the trial client", req.protocol)));
        }
        let addr = format!("{}:{}", req.url.host_str().unwrap_or_default(), req.url.port().unwrap_or(88));
        let mut s = TcpStream::connect(&addr).map_err(|e| err(format!("{e}")))?;
        s.set_read_timeout(Some(Duration::from_secs(10))).ok();
        s.write_all(&req.data).map_err(|e| err(format!("{e}")))?;
        let mut len = [0u8; 4];
        s.read_exact(&mut len).map_err(|e| err(format!("{e}")))?;
        let mut buf = vec![0u8; u32::from_be_bytes(len) as usize + 4];
        buf[..4].copy_from_slice(&len);
        s.read_exact(&mut buf[4..]).map_err(|e| err(format!("{e}")))?;
        Ok(buf)
    }
}

enum Ssp { Ntlm(Ntlm), Kerb(Kerberos), Nego(Negotiate) }

struct A { ssp: Ssp, cred: CredH, target: String, flags: ClientRequestFlags, done: bool }
enum CredH {
    Ntlm(<Ntlm as SspiImpl>::CredentialsHandle),
    Kerb(<Kerberos as SspiImpl>::CredentialsHandle),
    Nego(<Negotiate as SspiImpl>::CredentialsHandle),
}

macro_rules! run_step {
    ($ssp:expr, $cred:expr, $a:expr, $input:expr, $out:expr) => {{
        let mut b = $ssp.initialize_security_context()
            .with_credentials_handle($cred)
            .with_context_requirements($a.flags)
            .with_target_data_representation(DataRepresentation::Native)
            .with_target_name(&$a.target)
            .with_input($input)
            .with_output($out);
        $ssp.initialize_security_context_impl(&mut b).map_err(|e| e.to_string())?.resolve_with_client(&TcpKdc).map_err(|e| e.to_string())?
    }};
}

impl Authenticator for A {
    fn step(&mut self, server_token: Option<&[u8]>) -> Result<Option<Vec<u8>>, String> {
        let mut input = vec![SecurityBuffer::new(server_token.unwrap_or(&[]).to_vec(), BufferType::Token)];
        let mut out = vec![SecurityBuffer::new(Vec::new(), BufferType::Token)];
        let status = match (&mut self.ssp, &mut self.cred) {
            (Ssp::Ntlm(s), CredH::Ntlm(c)) => {
                let mut b = s.initialize_security_context().with_credentials_handle(c).with_context_requirements(self.flags)
                    .with_target_data_representation(DataRepresentation::Native).with_target_name(&self.target).with_input(&mut input).with_output(&mut out);
                let r = s.initialize_security_context_impl(&mut b).map_err(|e| e.to_string())?.resolve_with_client(&TcpKdc).map_err(|e| e.to_string())?;
                if [SecurityStatus::CompleteAndContinue, SecurityStatus::CompleteNeeded].contains(&r.status) {
                    s.complete_auth_token(&mut out).map_err(|e| e.to_string())?;
                }
                r.status
            }
            (Ssp::Kerb(s), CredH::Kerb(c)) => run_step!(s, c, self, &mut input, &mut out).status,
            (Ssp::Nego(s), CredH::Nego(c)) => run_step!(s, c, self, &mut input, &mut out).status,
            _ => return Err("internal: mismatched credentials".into()),
        };
        self.done = !matches!(status, SecurityStatus::ContinueNeeded | SecurityStatus::CompleteAndContinue);
        let tok = std::mem::take(&mut out[0].buffer);
        Ok(if tok.is_empty() { None } else { Some(tok) })
    }
    fn complete(&self) -> bool { self.done }
}

fn main() {
    let a = args();
    let kdc = std::env::var("XDL_KDC").unwrap_or_else(|_| "tcp://dc.xdl.test:88".into());
    let realm = std::env::var("XDL_REALM").unwrap_or_else(|_| "XDL.TEST".into());
    let domain = std::env::var("XDL_DOMAIN").unwrap_or_else(|_| "XDL".into());
    let client_name = "trial-client".to_string();
    let target = format!("HTTP/{}", a.host);
    let mut auth = match a.mode.as_str() {
        "ntlm" => {
            let id = AuthIdentity { username: Username::new(&a.user, Some(&domain)).unwrap(), password: a.pass.clone().into() };
            let mut ntlm = Ntlm::new();
            let cred = ntlm.acquire_credentials_handle().with_credential_use(CredentialUse::Outbound).with_auth_data(&id).execute(&mut ntlm).unwrap().credentials_handle;
            A { ssp: Ssp::Ntlm(ntlm), cred: CredH::Ntlm(cred), target, flags: ClientRequestFlags::CONFIDENTIALITY | ClientRequestFlags::ALLOCATE_MEMORY, done: false }
        }
        "kerberos" => {
            let id = AuthIdentity { username: Username::parse(&format!("{}@{realm}", a.user)).unwrap(), password: a.pass.clone().into() };
            let mut k = Kerberos::new_client_from_config(KerberosConfig::new_with_kdc_url(&kdc, client_name)).unwrap();
            let cred = k.acquire_credentials_handle().with_credential_use(CredentialUse::Outbound).with_auth_data(&id.into()).execute(&mut k).unwrap().credentials_handle;
            A { ssp: Ssp::Kerb(k), cred: CredH::Kerb(cred), target, flags: ClientRequestFlags::MUTUAL_AUTH, done: false }
        }
        "negotiate" => {
            let id = AuthIdentity { username: Username::parse(&format!("{}@{realm}", a.user)).unwrap(), password: a.pass.clone().into() };
            let cfg = NegotiateConfig::new(Box::new(KerberosConfig::new_with_kdc_url(&kdc, client_name.clone())), None, client_name);
            let mut n = Negotiate::new_client(cfg).unwrap();
            let cred = n.acquire_credentials_handle().with_credential_use(CredentialUse::Outbound).with_auth_data(&id.into()).execute(&mut n).unwrap().credentials_handle;
            A { ssp: Ssp::Nego(n), cred: CredH::Nego(cred), target, flags: ClientRequestFlags::MUTUAL_AUTH, done: false }
        }
        m => { eprintln!("unknown mode {m}"); std::process::exit(64) }
    };
    let scheme = if a.mode == "ntlm" { "NTLM" } else { "Negotiate" };
    let mut c = Conn::open(&a.host, a.port).expect("connect");
    let r = http_auth(&mut c, scheme, &a.path, &mut auth);
    std::process::exit(report("sspi 0.24.0", &a.mode, r));
}
