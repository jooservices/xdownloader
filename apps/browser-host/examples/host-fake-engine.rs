//! A stand-in for the engine program, for the tests of the host.
//!
//! It takes `--no-browser --home <folder>`, writes `engine.json` and `engine.key` there and answers
//! below `/api/v1`: `/health`, an echo of every other call, `/big` (a body above 1 MB) and
//! `/events` (two events, then the end). While the file `silent` is in the folder it writes
//! nothing and ends after two seconds. It ends when the file `stop` appears.
use std::path::{Path, PathBuf};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::TcpListener;

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

async fn answer(request: Request<Incoming>) -> Result<Response<Full<Bytes>>, std::io::Error> {
    let route = request
        .uri()
        .path()
        .trim_start_matches("/api/v1")
        .to_owned();
    let query = request.uri().query().unwrap_or_default().to_owned();
    let method = request.method().to_string();
    let header = |name: &str| {
        let seen = request.headers().get(name);
        seen.and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    let (auth, tag) = (header("authorization"), header("x-test"));
    let bytes = request.into_body().collect().await.map(|b| b.to_bytes());
    let body: Value = serde_json::from_slice(&bytes.unwrap_or_default()).unwrap_or(Value::Null);
    let granted = auth == format!("Bearer {KEY}");
    let (status, text) = match route.as_str() {
        _ if !granted => (401, json!({"code": "access.no_key"}).to_string()),
        "/health" => (200, json!({"status": "ready"}).to_string()),
        "/big" => (200, json!({"data": "x".repeat(1_200_000)}).to_string()),
        "/empty" => (204, String::new()),
        "/events" => (
            200,
            format!(
                "data: {}\n\ndata: {}\n\n",
                json!({"kinds": query}),
                json!({"n": 2})
            ),
        ),
        _ => (
            200,
            json!({"method": method, "route": route, "body": body, "x_test": tag}).to_string(),
        ),
    };
    let response = Response::builder()
        .status(status)
        .body(Full::new(Bytes::from(text)));
    response.map_err(std::io::Error::other)
}

async fn serve(listener: TcpListener, stop: PathBuf) {
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { continue };
                let service = service_fn(answer);
                tokio::spawn(hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), service));
            }
            () = tokio::time::sleep(Duration::from_millis(20)), if stop.exists() => return,
            () = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
    }
}

fn announce(home: &Path, port: u16) {
    let file = json!({"port": port, "pid": std::process::id(), "version": "0.0.1-test"});
    std::fs::write(home.join("engine.key"), KEY).expect("the key is written");
    std::fs::write(home.join("engine.json"), file.to_string()).expect("engine.json is written");
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let at = args.iter().position(|a| a == "--home").expect("--home");
    let home = PathBuf::from(&args[at + 1]);
    if home.join("silent").exists() {
        tokio::time::sleep(Duration::from_secs(2)).await;
        return;
    }
    if home.join("yield").exists() {
        // Another engine holds the home: say that this one started, then end with code 3.
        std::fs::write(home.join("started"), "").expect("the marker");
        std::process::exit(3);
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    announce(&home, listener.local_addr().expect("an address").port());
    serve(listener, home.join("stop")).await;
    let _ = std::fs::remove_file(home.join("engine.json"));
}
