//! Candidate D (NTLM only): `ntlmclient` 0.2.0, a library of raw NTLM messages. Mode: ntlm.
use e3_9_5_trial::*;
use ntlmclient::{Credentials, Flags, Message, NegotiateMessage, get_ntlm_time, respond_challenge_ntlm_v2};

struct A { creds: Credentials, step: u8 }
impl Authenticator for A {
    fn step(&mut self, t: Option<&[u8]>) -> Result<Option<Vec<u8>>, String> {
        self.step += 1;
        let Some(t) = t else {
            let flags = Flags::NEGOTIATE_UNICODE | Flags::REQUEST_TARGET | Flags::NEGOTIATE_NTLM | Flags::NEGOTIATE_TARGET_INFO | Flags::NEGOTIATE_NTLM2_KEY | Flags::NEGOTIATE_128BIT;
            let m = Message::Negotiate(NegotiateMessage { flags, supplied_domain: String::new(), supplied_workstation: String::new(), os_version: Default::default() });
            return m.to_bytes().map(Some).map_err(|e| format!("{e:?}"));
        };
        let Message::Challenge(ch) = Message::try_from(t).map_err(|e| format!("{e:?}"))? else { return Err("not a challenge".into()) };
        let ti: Vec<u8> = ch.target_information.iter().flat_map(|e| e.to_bytes()).collect();
        let resp = respond_challenge_ntlm_v2(ch.challenge, &ti, get_ntlm_time(), &self.creds);
        resp.to_message(&self.creds, "TRIAL", ch.flags).to_bytes().map(Some).map_err(|e| format!("{e:?}"))
    }
    fn complete(&self) -> bool { self.step >= 2 }
}

fn main() {
    let a = args();
    let mut au = A { creds: Credentials { username: a.user.clone(), password: a.pass.clone(), domain: std::env::var("XDL_DOMAIN").unwrap_or_else(|_| "XDL".into()) }, step: 0 };
    let r = Conn::open(&a.host, a.port).map_err(|e| e.to_string()).and_then(|mut c| http_auth(&mut c, "NTLM", &a.path, &mut au));
    std::process::exit(report("ntlmclient 0.2.0", &a.mode, r));
}
