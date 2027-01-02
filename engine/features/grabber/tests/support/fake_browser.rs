//! A browser that is not one: the modes of a test that needs a browser which does not start, ends
//! at once, ends during the scan or never answers. The mode is the name of the folder that holds
//! this program; the arguments it got are written to `args.txt` next to it. A small Rust program,
//! not a script, so that it runs on Windows too.
use std::env;
use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio, exit};
use std::thread::sleep;
use std::time::Duration;
use tokio_tungstenite::tungstenite::{Message, accept};

fn main() {
    let arguments: Vec<String> = env::args().skip(1).collect();
    if arguments.first().map(String::as_str) == Some("--sleep") {
        sleep(Duration::from_secs(120));
        return;
    }
    let exe = env::current_exe().unwrap();
    let home = exe.parent().unwrap().to_path_buf();
    fs::write(home.join("args.txt"), arguments.join("\n")).unwrap();
    let mode = home.file_name().unwrap().to_string_lossy().into_owned();
    match mode.as_str() {
        "sandbox" => {
            eprintln!(
                "[1:1:0101/000000.000000:FATAL:zygote_host_impl_linux.cc:145] No usable sandbox!"
            );
            exit(1);
        }
        "exit" => {
            let _children = spawn_sleepers(profile_of(&arguments));
            exit(0);
        }
        "crash" => serve(&arguments, &home, false),
        "hang" => serve(&arguments, &home, true),
        _ => exit(2),
    }
}

fn profile_of(arguments: &[String]) -> &str {
    arguments
        .iter()
        .find_map(|argument| argument.strip_prefix("--user-data-dir="))
        .unwrap()
}

/// Starts two sleeping children of this fake browser, in its process group, carrying the profile
/// argument so that a test can find them in the process list.
fn spawn_sleepers(profile: &str) -> Vec<Child> {
    (0..2)
        .map(|_| {
            Command::new(env::current_exe().unwrap())
                .args(["--sleep", &format!("--user-data-dir={profile}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect()
}

/// Writes the file with the port like a browser, accepts the socket of the DevTools and then ends
/// (`crash`) or never answers (`hang`), with two children that sleep.
fn serve(arguments: &[String], home: &Path, hang: bool) {
    let profile = profile_of(arguments);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let _children = spawn_sleepers(profile);
    let mut file = fs::File::create(PathBuf::from(profile).join("DevToolsActivePort")).unwrap();
    write!(file, "{port}\n/devtools/browser/fake\n").unwrap();
    drop(file);
    let (stream, _) = listener.accept().unwrap();
    let mut socket = accept(stream).unwrap();
    let _ = fs::write(home.join("connected.txt"), "yes");
    if hang {
        // Answer the calls that prepare the page and nothing after the navigation, until the scan
        // kills us.
        while let Ok(Message::Text(text)) = socket.read() {
            let call: serde_json::Value = serde_json::from_str(&text).unwrap();
            let Some(result) = prepared(call["method"].as_str().unwrap_or("")) else {
                continue;
            };
            let reply = serde_json::json!({ "id": call["id"], "result": result });
            socket.send(Message::text(reply.to_string())).unwrap();
        }
        sleep(Duration::from_secs(120));
    }
    let _ = socket.read();
    exit(3);
}

/// The answer to a call of the preparation; `None` for the navigation, which is never answered.
fn prepared(method: &str) -> Option<serde_json::Value> {
    match method {
        "Target.createBrowserContext" => Some(serde_json::json!({ "browserContextId": "c" })),
        "Target.createTarget" => Some(serde_json::json!({ "targetId": "t" })),
        "Target.attachToTarget" => Some(serde_json::json!({ "sessionId": "s" })),
        "Page.navigate" => None,
        _ => Some(serde_json::json!({})),
    }
}
