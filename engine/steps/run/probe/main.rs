//! Helper program of the tests of the step. It never runs in the product.
//!
//! First argument `exit <code>`: ends with that code. `hang`: never ends. `tree`: starts a child
//! that beats forever and waits for it. `beat`: appends a byte to `<this program>.beat` every 50 ms.
//! Anything else: appends its arguments, one per line, to `<this program>.out`.
use std::env;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::process::{self, Command};
use std::thread::sleep;
use std::time::Duration;

fn side_file(kind: &str) -> PathBuf {
    let mut name = env::current_exe().expect("own path").into_os_string();
    name.push(".");
    name.push(kind);
    PathBuf::from(name)
}

fn append(kind: &str, bytes: &[u8]) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(side_file(kind))
        .expect("side file");
    file.write_all(bytes).expect("write");
}

fn hang() -> ! {
    loop {
        sleep(Duration::from_secs(1));
    }
}

fn beat() -> ! {
    loop {
        append("beat", b".");
        sleep(Duration::from_millis(50));
    }
}

fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    match args.first().and_then(|a| a.to_str()) {
        Some("exit") => {
            let code = args
                .get(1)
                .and_then(|a| a.to_str())
                .and_then(|a| a.parse().ok());
            process::exit(code.unwrap_or(0));
        }
        Some("hang") => hang(),
        Some("beat") => beat(),
        Some("tree") => {
            let mut child = Command::new(env::current_exe().expect("own path"))
                .arg("beat")
                .spawn()
                .expect("child");
            // The child never ends, so this waits as long as `hang` would.
            child.wait().expect("wait");
        }
        _ => {
            for arg in &args {
                append("out", arg.to_string_lossy().as_bytes());
                append("out", b"\n");
            }
        }
    }
}
