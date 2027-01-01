//! Baseline for the size measurement: the shared HTTP code and base64, no security library.
use e3_9_5_trial::*;
struct None_;
impl Authenticator for None_ {
    fn step(&mut self, _t: Option<&[u8]>) -> Result<Option<Vec<u8>>, String> { Err("no library".into()) }
    fn complete(&self) -> bool { false }
}
fn main() {
    let a = args();
    let mut c = Conn::open(&a.host, a.port).expect("connect");
    let r = http_auth(&mut c, if a.mode == "ntlm" { "NTLM" } else { "Negotiate" }, &a.path, &mut None_);
    std::process::exit(report("baseline", &a.mode, r));
}
