//! The TLS fingerprint server of the trial XDWL-152 (`tests/fingerprint/`), started for a test.
//! It reads the first message of the handshake and refuses a client that is not Chrome.
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
};
use tempfile::TempDir;

/// The JA4 of the hello of `wreq_util::Emulation::Chrome142`, as the trial measured it.
pub const CHROME_142: &str = "t13d1516h2_8daaf6152771_d8a2da3f94cd";

/// One line of the log of the server: what it saw in one hello.
pub struct Hello {
    pub verdict: String,
    pub ja4: String,
}

pub struct Fingerprint {
    child: Child,
    dir: TempDir,
    pub port: u16,
    /// The certificate of the server, DER.
    pub certificate: Vec<u8>,
}

impl Fingerprint {
    /// Starts the server with a policy of `tests/fingerprint/` and a file of `size` bytes, and
    /// returns when it listens. It waits for the line of the server and stops at once when the
    /// process has ended; there is no time limit.
    pub fn start(policy: &str, size: u64) -> Self {
        let dir = TempDir::new().unwrap();
        let made = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        let (cert, key) = (dir.path().join("server.pem"), dir.path().join("server.key"));
        fs::write(&cert, made.cert.pem()).unwrap();
        fs::write(&key, made.signing_key.serialize_pem()).unwrap();
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fingerprint");
        let mut child = Command::new(if cfg!(windows) { "python" } else { "python3" })
            .arg(folder.join("fingerprint_server.py"))
            .args(["--port", "0", "--size", &size.to_string()])
            .arg("--cert")
            .arg(&cert)
            .arg("--key")
            .arg(&key)
            .arg("--log")
            .arg(dir.path().join("hellos.jsonl"))
            .arg("--policy")
            .arg(folder.join(policy))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        assert!(out.read_line(&mut line).unwrap() > 0, "the server ended");
        let port = line
            .split_whitespace()
            .nth(1)
            .and_then(|at| at.rsplit(':').next())
            .and_then(|port| port.parse().ok())
            .unwrap_or_else(|| panic!("no port in {line:?}"));
        Self {
            child,
            dir,
            port,
            certificate: made.cert.der().to_vec(),
        }
    }

    /// Every hello the server has judged so far, in order.
    pub fn hellos(&self) -> Vec<Hello> {
        let log = fs::read_to_string(self.dir.path().join("hellos.jsonl")).unwrap_or_default();
        log.lines()
            .map(|line| {
                let record: Value = serde_json::from_str(line).unwrap();
                Hello {
                    verdict: record["verdict"].as_str().unwrap().to_owned(),
                    ja4: record["ja4"].as_str().unwrap().to_owned(),
                }
            })
            .collect()
    }
}

impl Drop for Fingerprint {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
