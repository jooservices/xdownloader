//! The engine program: started with a home folder of its own, asked through its API, killed.
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::fail::failed;

/// How the engine of one run is started.
pub struct Setup {
    /// The program.
    pub program: PathBuf,
    /// The home folder of the engine.
    pub home: PathBuf,
    /// The folder of the fake user: the engine saves into its `Downloads`.
    pub user: PathBuf,
    /// Where the output of the engine goes; each start adds to it.
    pub log: PathBuf,
}

/// A running engine. It is killed when the value is dropped, so no engine is left behind.
pub struct Engine {
    child: Child,
    port: u16,
    key: String,
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A free port of 127.0.0.1.
fn free_port() -> Result<u16, String> {
    let socket = TcpListener::bind(("127.0.0.1", 0)).map_err(failed("no free port"))?;
    Ok(socket.local_addr().map_err(failed("no free port"))?.port())
}

fn output(log: &Path) -> Result<File, String> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(failed("cannot write the log"))
}

fn spawn(setup: &Setup) -> Result<Child, String> {
    let address = format!("127.0.0.1:{}", free_port()?);
    let downloads = setup.user.join("Downloads");
    let log = output(&setup.log)?;
    let err = log.try_clone().map_err(failed("cannot write the log"))?;
    Command::new(&setup.program)
        .args(["--no-browser", "--listen", &address, "--home"])
        .arg(&setup.home)
        .env("XDOWNLOADER_HOME", &setup.home)
        .env("HOME", &setup.user)
        .env("USERPROFILE", &setup.user)
        .env("XDG_DOWNLOAD_DIR", downloads)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err)
        .spawn()
        .map_err(failed("cannot start the engine program"))
}

/// The port of `engine.json` when it names this process.
fn port_of(home: &Path, pid: u32) -> Option<u16> {
    let text = std::fs::read_to_string(home.join("engine.json")).ok()?;
    let file: Value = serde_json::from_str(&text).ok()?;
    let same = file["pid"].as_u64() == Some(u64::from(pid));
    u16::try_from(file["port"].as_u64()?).ok().filter(|_| same)
}

/// The port and the key once the engine has written `engine.json`; `None` while it has not.
fn ready(setup: &Setup, pid: u32) -> Result<Option<(u16, String)>, String> {
    let Some(port) = port_of(&setup.home, pid) else {
        return Ok(None);
    };
    let key = std::fs::read_to_string(setup.home.join("engine.key"))
        .map_err(failed("the engine made no key"))?;
    Ok(Some((port, key.trim().to_owned())))
}

/// Starts the engine and returns when it has written `engine.json`; fails when it ends first.
pub fn start(setup: &Setup, wait: Duration) -> Result<Engine, String> {
    let child = spawn(setup)?;
    let mut engine = Engine {
        child,
        port: 0,
        key: String::new(),
    };
    let begin = Instant::now();
    while begin.elapsed() < wait {
        if let Some((port, key)) = ready(setup, engine.child.id())? {
            (engine.port, engine.key) = (port, key);
            return Ok(engine);
        }
        if let Some(status) = engine.child.try_wait().map_err(failed("wait"))? {
            return Err(format!("the engine ended at its start with {status}"));
        }
        sleep(Duration::from_millis(20));
    }
    Err("the engine did not write engine.json in time".to_owned())
}

impl Engine {
    /// One request to the API with the key; the status and the body as JSON (null when it is none).
    pub fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), String> {
        let text = body.map(Value::to_string).unwrap_or_default();
        let request = format!(
            "{method} /api/v1{path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\n\
             Idempotency-Key: crash-test-{}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{text}",
            self.port,
            self.key,
            self.port,
            text.len()
        );
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).map_err(failed("connect"))?;
        stream
            .write_all(request.as_bytes())
            .map_err(failed("send"))?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).map_err(failed("read"))?;
        let (head, body) = answer.split_once("\r\n\r\n").unwrap_or((&answer, ""));
        let status = head.split(' ').nth(1).and_then(|code| code.parse().ok());
        Ok((
            status.unwrap_or(0),
            serde_json::from_str(body).unwrap_or(Value::Null),
        ))
    }
}
