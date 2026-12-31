//! A stand-in for the engine, for the tests of crash-test: the words, the files of the home folder
//! and the two routes that the tool uses. The environment variable FAKE_MODE makes it misbehave:
//! `skip` (the writer drops one block), `nofile` (completed, but nothing was written), `refuse`
//! (the add is refused), `garbage` (the answer to the add is no JSON), `fail` (the download fails),
//! `hang` (the download is never found), `exit` (ends at once), `nokey` (no key is made).
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::thread;

fn word(name: &str) -> PathBuf {
    let words: Vec<String> = std::env::args().collect();
    let at = words.iter().position(|w| w == name).expect("a word");
    PathBuf::from(&words[at + 1])
}

fn mode() -> String {
    std::env::var("FAKE_MODE").unwrap_or_default()
}

fn read_request(stream: &mut TcpStream) -> (String, String) {
    let mut data = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let read = stream.read(&mut chunk).expect("read");
        data.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&data).into_owned();
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let wanted = head
            .lines()
            .find_map(|l| l.strip_prefix("Content-Length: "))
            .map_or(0, |n| n.parse::<usize>().expect("a number"));
        if body.len() >= wanted {
            return (
                head.lines().next().unwrap_or_default().to_owned(),
                body.to_owned(),
            );
        }
    }
}

fn reply(stream: &mut TcpStream, status: &str, body: &str) {
    let text = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(text.as_bytes()).expect("write");
}

/// The file of the link, whole.
fn fetch(url: &str) -> Vec<u8> {
    let address = url
        .trim_start_matches("http://")
        .split('/')
        .next()
        .expect("an address");
    let mut stream = TcpStream::connect(address).expect("connect");
    let request =
        format!("GET /crash.bin HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).expect("send");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).expect("read");
    let at = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a head");
    answer.split_off(at + 4)
}

fn download(home: &Path, url: &str) {
    let mut bytes = fetch(url);
    let mode = mode();
    if mode == "skip" {
        bytes.drain(70_000..70_000 + 65_536);
    }
    let folder = PathBuf::from(std::env::var("XDG_DOWNLOAD_DIR").expect("a folder")).join("Khác");
    if mode != "nofile" {
        std::fs::create_dir_all(&folder).expect("a folder");
        std::fs::write(folder.join("crash.bin"), bytes).expect("write the file");
    }
    std::fs::write(home.join("done"), "").expect("write");
}

fn serve(stream: &mut TcpStream, home: &Path) {
    let (line, body) = read_request(stream);
    let mode = mode();
    match (line.split(' ').next().unwrap_or_default(), mode.as_str()) {
        ("POST", "refuse") => reply(stream, "500 Fake", "{}"),
        ("POST", "garbage") => reply(stream, "201 Fake", "x"),
        ("POST", _) => {
            let url = serde_json::from_str::<serde_json::Value>(&body).expect("JSON")["url"]
                .as_str()
                .expect("a link")
                .to_owned();
            std::fs::write(home.join("url"), &url).expect("write");
            let home = home.to_path_buf();
            thread::spawn(move || download(&home, &url));
            reply(stream, "201 Fake", "{\"id\":\"d1\"}");
        }
        (_, "hang") => reply(stream, "404 Fake", "{}"),
        (_, "fail") => reply(
            stream,
            "200 Fake",
            "{\"state\":\"failed\",\"failure\":{\"code\":\"disk.full\"}}",
        ),
        _ if home.join("done").exists() => reply(stream, "200 Fake", "{\"state\":\"completed\"}"),
        _ => reply(stream, "200 Fake", "{\"state\":\"running\"}"),
    }
}

fn main() {
    if mode() == "exit" {
        std::process::exit(3);
    }
    let (home, listen) = (word("--home"), word("--listen"));
    let listener = TcpListener::bind(listen.to_string_lossy().as_ref()).expect("bind");
    let port = listener.local_addr().expect("address").port();
    std::fs::create_dir_all(&home).expect("a home");
    if mode() != "nokey" {
        std::fs::write(home.join("engine.key"), "0123456789abcdef\n").expect("write");
    }
    let json = format!(
        "{{\"port\":{port},\"pid\":{},\"version\":\"0\"}}",
        std::process::id()
    );
    std::fs::write(home.join("engine.json"), json).expect("write");
    if let (Ok(url), false) = (
        std::fs::read_to_string(home.join("url")),
        home.join("done").exists(),
    ) {
        let home = home.clone();
        thread::spawn(move || download(&home, &url));
    }
    for mut stream in listener.incoming().flatten() {
        serve(&mut stream, &home);
    }
}
