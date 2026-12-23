use std::io::Write;

use serde_json::Value;

use crate::{Routes, compare, document};

const USAGE: &str = "usage: openapi            print the description of the code\n       openapi check FILE print what the code says and FILE does not; exit 1 when there is a difference";

/// The program `openapi`: returns the exit code.
pub fn run(args: &[String], routes: Vec<Routes>, out: &mut impl Write, err: &mut impl Write) -> u8 {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let (stream, code, text) = match words.as_slice() {
        [] => (
            Stream::Out,
            0,
            document(routes)
                .to_yaml()
                .expect("a description is always yaml"),
        ),
        ["check", file] => check(file, routes),
        _ => (Stream::Err, 2, USAGE.to_string()),
    };
    let target: &mut dyn Write = match stream {
        Stream::Out => out,
        Stream::Err => err,
    };
    writeln!(target, "{}", text.trim_end()).ok();
    code
}

enum Stream {
    Out,
    Err,
}

fn check(file: &str, routes: Vec<Routes>) -> (Stream, u8, String) {
    let approved = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) => return (Stream::Err, 1, format!("cannot read {file}: {e}")),
    };
    let approved: Value = match serde_yaml_ng::from_str(&approved) {
        Ok(value) => value,
        Err(e) => return (Stream::Err, 1, format!("cannot parse {file}: {e}")),
    };
    let code = serde_json::to_value(document(routes)).expect("a description is always json");
    let report = compare(&code, &approved);
    if report.is_empty() {
        (Stream::Out, 0, "api: ok".to_string())
    } else {
        (Stream::Err, 1, report.join("\n"))
    }
}
