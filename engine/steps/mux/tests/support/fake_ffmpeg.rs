//! Stands in for ffmpeg in the tests. It never runs in the product.
//!
//! It reads its arguments the way ffmpeg does: every `-i` is an input, `-f` is the format, the last
//! argument is the output. What it does is written in its input files, one directive per line:
//!
//! - `say <text>`: prints the text on stderr; `crlf <text>` does the same with the line ending of Windows
//! - `bare <text>`: prints the text without a line ending; `raw`: prints bytes that are no text
//! - `partial`: writes the output at once, as ffmpeg does while it works
//! - `lines <n>`: prints `ffmpeg line 1` to `ffmpeg line <n>` on stderr
//! - `leak`: prints lines that hold the paths of the call, a link with a query and a cookie header
//! - `hang`: never ends, and appends a byte to `<output>.beat` every 50 ms
//! - `exit <n>`: ends with this code (the output is not written)
//! - `abort`: ends without a code, as if a signal ended it (Unix: a kill by itself; Windows: abort)
//!
//! A list for the concat reader (a file that ends in `.concat`) is copied to `<name>.seen` in the folder of the
//! output before it is read, because the step removes its lists when the call ends.
//!
//! Without `exit` or `abort` it writes the output and ends with 0. Every call appends its arguments
//! to `xd-fake-ffmpeg.calls` next to the output: one line per call, the arguments joined by `\u{1f}`.
use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process;
use std::thread::sleep;
use std::time::Duration;

const SEPARATOR: char = '\u{1f}';

/// The inputs, the format and the output of one call.
struct Call {
    inputs: Vec<PathBuf>,
    format: Option<OsString>,
    output: PathBuf,
}

fn parse(args: &[OsString]) -> Call {
    let mut inputs = Vec::new();
    let mut format = None;
    for pair in args.windows(2) {
        match pair[0].to_str() {
            Some("-i") => inputs.push(PathBuf::from(&pair[1])),
            Some("-f") => format = Some(pair[1].clone()),
            _ => {}
        }
    }
    Call {
        inputs,
        format,
        output: PathBuf::from(args.last().expect("an output")),
    }
}

fn record(call: &Call, args: &[OsString]) {
    let line: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let file = call
        .output
        .parent()
        .expect("a folder")
        .join("xd-fake-ffmpeg.calls");
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .expect("calls file");
    writeln!(file, "{}", line.join(&SEPARATOR.to_string())).expect("write");
}

fn side(output: &Path, kind: &str) -> PathBuf {
    let mut name = output.as_os_str().to_owned();
    name.push(".");
    name.push(kind);
    PathBuf::from(name)
}

fn hang(output: &Path) -> ! {
    let beat = side(output, "beat");
    loop {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&beat)
            .expect("beat file");
        file.write_all(b".").expect("beat");
        sleep(Duration::from_millis(50));
    }
}

/// Ends without an exit code where the system has such a thing: a signal. Elsewhere it aborts.
fn vanish() -> ! {
    if cfg!(unix) {
        let _ = process::Command::new("kill")
            .args(["-9", &process::id().to_string()])
            .status();
        sleep(Duration::from_secs(30));
    }
    process::abort()
}

fn leak(call: &Call) {
    for input in &call.inputs {
        eprintln!("Input #0, from '{}':", input.display());
        eprintln!(
            "{}: Invalid data found when processing input",
            input.file_name().expect("a name").to_string_lossy()
        );
    }
    eprintln!(
        "Output #0, to '{}':",
        call.output.file_name().expect("a name").to_string_lossy()
    );
    eprintln!("Opening 'https://cdn.example.com/private/path/clip.mp4?token=SECRET' for reading");
    eprintln!("Cookie: session=SECRET");
}

/// What the directives say: `Some(code)` when the call ends at once.
fn act(directive: &str, call: &Call) -> Option<i32> {
    let (word, rest) = directive.split_once(' ').unwrap_or((directive, ""));
    match word {
        "say" => eprintln!("{rest}"),
        "crlf" => eprint!("{rest}\r\n"),
        "bare" => eprint!("{rest}"),
        "raw" => {
            let _ = std::io::stderr().write_all(b"bad \xff\xfe bytes\n");
        }
        "partial" => fs::write(&call.output, "half").expect("output"),
        "lines" => {
            for n in 1..=rest.parse::<u32>().expect("a count") {
                eprintln!("ffmpeg line {n}");
            }
        }
        "leak" => leak(call),
        "hang" => hang(&call.output),
        "abort" => vanish(),
        "exit" => return Some(rest.parse().expect("a code")),
        _ => {}
    }
    None
}

/// Keeps what a list said at the time of the call.
fn keep_lists(call: &Call) {
    for input in &call.inputs {
        let name = input.file_name().expect("a name").to_string_lossy();
        if name.ends_with(".concat") {
            let seen = call.output.with_file_name(format!("{name}.seen"));
            fs::copy(input, seen).expect("copy of a list");
        }
    }
}

/// The file a list names first: a list stands for the part it reads.
fn behind(input: &Path) -> PathBuf {
    let text = fs::read_to_string(input).unwrap_or_default();
    let first = text.lines().find_map(|line| line.strip_prefix("file '"));
    first.map_or_else(
        || input.to_path_buf(),
        |name| PathBuf::from(name.trim_end_matches('\'').replace("'\\''", "'")),
    )
}

fn directives(call: &Call) -> Vec<String> {
    let mut all = Vec::new();
    for input in &call.inputs {
        let input = if input.extension().is_some_and(|ending| ending == "concat") {
            behind(input)
        } else {
            input.clone()
        };
        match fs::read_to_string(&input) {
            Ok(text) => all.extend(text.lines().map(str::to_owned)),
            Err(_) => {
                eprintln!("{}: No such file or directory", input.display());
                process::exit(1);
            }
        }
    }
    all
}

fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    let call = parse(&args);
    record(&call, &args);
    keep_lists(&call);
    for directive in directives(&call) {
        if let Some(code) = act(&directive, &call) {
            process::exit(code);
        }
    }
    let format = call.format.unwrap_or_default();
    fs::write(
        &call.output,
        format!("output as {}\n", format.to_string_lossy()),
    )
    .expect("output");
}
