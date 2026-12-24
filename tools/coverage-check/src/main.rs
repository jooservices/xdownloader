//! Reads the line report (lcov) and the function and branch report (llvm-cov json) and lists every gap.
//! Functions and branches are merged by source location across all copies (instantiations).
//! Exit 0: every number reaches the limit. Exit 1: a gap exists. Exit 2: the input is unusable.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::ExitCode;

use serde_json::Value;

/// One kind of measurement: how many points exist and which of them no test ran.
#[derive(Default)]
struct Report {
    total: usize,
    missed: Vec<String>,
}

impl Report {
    fn percent(&self) -> f64 {
        if self.total == 0 {
            return 100.0;
        }
        (self.total - self.missed.len()) as f64 * 100.0 / self.total as f64
    }
}

struct Args {
    lcov: String,
    json: String,
    min: f64,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let [lcov, json, flag, value] = args else {
        return Err("usage: coverage-check <lines.lcov> <branches.json> --min <percent>".into());
    };
    if flag != "--min" {
        return Err(format!("unknown option {flag}"));
    }
    let min = value
        .parse::<f64>()
        .map_err(|_| format!("--min needs a number, got {value}"))?;
    Ok(Args {
        lcov: lcov.clone(),
        json: json.clone(),
        min,
    })
}

/// The one place that makes a path: `/` on every OS, relative to the working folder when it is inside.
fn show_path(file: &str) -> String {
    let file = file.replace('\\', "/");
    let cwd = std::env::current_dir().unwrap_or_default();
    let prefix = format!("{}/", cwd.to_string_lossy().replace('\\', "/"));
    file.strip_prefix(&prefix)
        .map_or_else(|| file.clone(), String::from)
}

/// The limit applies to production code only: a file inside the workspace (its shown path is
/// relative, so it neither starts with `/` nor with a drive letter) that has a `src` folder in
/// its path. Test folders, test doubles and the sources of other packages are not measured.
fn measured(shown: &str) -> bool {
    let absolute = shown.starts_with('/') || shown.as_bytes().get(1) == Some(&b':');
    !absolute && shown.split('/').any(|part| part == "src")
}

fn parse_lcov(text: &str) -> Report {
    let mut lines = Report::default();
    let mut file = String::new();
    for row in text.lines() {
        let (key, value) = row.split_once(':').unwrap_or((row, ""));
        match key {
            "SF" => file = show_path(value),
            "DA" => count_line(&mut lines, &file, value),
            _ => {}
        }
    }
    lines
}

fn count_line(lines: &mut Report, file: &str, value: &str) {
    if !measured(file) {
        return;
    }
    let mut parts = value.split(',');
    let (line, hits) = (parts.next().unwrap_or("0"), parts.next().unwrap_or("0"));
    lines.total += 1;
    if hits == "0" {
        lines.missed.push(format!("{file}:{line}: line not run"));
    }
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn number(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// A generic function or closure is compiled once per test crate and llvm-cov lists every copy.
/// The copies are merged by source location (file, start line, start column): the function
/// counts as run when ANY copy ran.
fn parse_functions(json: &Value) -> Report {
    let mut seen: BTreeMap<(String, u64, u64), (String, bool)> = BTreeMap::new();
    for function in items(&json["data"]).flat_map(|data| items(&data["functions"])) {
        let file = show_path(function["filenames"][0].as_str().unwrap_or(""));
        if !measured(&file) {
            continue;
        }
        let Some(start) = items(&function["regions"]).next() else {
            continue; // compiler-made closure: no source text, nothing to run
        };
        let key = (file, number(&start[0]), number(&start[1]));
        let name = function["name"].as_str().unwrap_or("");
        let name = format!("{:#}", rustc_demangle::demangle(name));
        let slot = seen.entry(key).or_insert((name, false));
        slot.1 |= number(&function["count"]) > 0;
    }
    let mut report = Report {
        total: seen.len(),
        missed: Vec::new(),
    };
    for ((file, line, _), (name, _)) in seen.iter().filter(|(_, (_, run))| !run) {
        report
            .missed
            .push(format!("{file}:{line}: function {name} not run"));
    }
    report
}

/// The copies of a branch are merged by source location (file, start and end of the condition);
/// each side counts as run when ANY copy ran it.
fn parse_branches(json: &Value) -> Report {
    let mut seen: BTreeMap<(String, [u64; 4]), [bool; 2]> = BTreeMap::new();
    for file in items(&json["data"]).flat_map(|data| items(&data["files"])) {
        let name = show_path(file["filename"].as_str().unwrap_or(""));
        if !measured(&name) {
            continue;
        }
        for branch in items(&file["branches"]) {
            let key = (name.clone(), [0, 1, 2, 3].map(|i| number(&branch[i])));
            let sides = seen.entry(key).or_insert([false; 2]);
            sides[0] |= number(&branch[4]) > 0;
            sides[1] |= number(&branch[5]) > 0;
        }
    }
    let mut report = Report {
        total: seen.len() * 2,
        missed: Vec::new(),
    };
    for ((file, at), sides) in &seen {
        for (side, run) in ["true", "false"].into_iter().zip(sides) {
            if !run {
                let line = at[0];
                report
                    .missed
                    .push(format!("{file}:{line}: branch {side} side not run"));
            }
        }
    }
    report
}

fn read(path: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|error| format!("cannot read {path}: {error}"))
}

fn measure(args: &Args) -> Result<[(&'static str, Report); 3], String> {
    let lines = parse_lcov(&read(&args.lcov)?);
    let json = serde_json::from_str(&read(&args.json)?)
        .map_err(|error| format!("{}: {error}", args.json))?;
    Ok([
        ("lines", lines),
        ("functions", parse_functions(&json)),
        ("branches", parse_branches(&json)),
    ])
}

fn summarize(reports: &[(&str, Report)], min: f64) -> (String, bool) {
    let mut out = String::new();
    let mut ok = true;
    for (name, report) in reports {
        for gap in &report.missed {
            let _ = writeln!(out, "{gap}");
        }
        let percent = report.percent();
        ok &= percent >= min;
        let _ = writeln!(
            out,
            "{name} {percent:.2}% ({} of {} run)",
            report.total - report.missed.len(),
            report.total
        );
    }
    (out, ok)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = parse_args(&args)
        .and_then(|parsed| measure(&parsed).map(|reports| summarize(&reports, parsed.min)));
    match outcome {
        Ok((text, ok)) => {
            print!("{text}");
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(message) => {
            eprintln!("coverage-check: {message}");
            ExitCode::from(2)
        }
    }
}
