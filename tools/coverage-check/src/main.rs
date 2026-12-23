//! Reads the line report (lcov) and the branch report (llvm-cov json) and lists every gap.
//! Exit 0: every number reaches the limit. Exit 1: a gap exists. Exit 2: the input is unusable.

use std::fmt::Write as _;
use std::path::Path;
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

/// Paths are shown with `/` and relative to the working folder.
fn show_path(file: &str) -> String {
    let cwd = std::env::current_dir().unwrap_or_default();
    let path = Path::new(file);
    path.strip_prefix(&cwd)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn parse_lcov(text: &str) -> (Report, Report) {
    let (mut lines, mut functions) = (Report::default(), Report::default());
    let mut file = String::new();
    let mut names: Vec<(String, String)> = Vec::new();
    for row in text.lines() {
        let (key, value) = row.split_once(':').unwrap_or((row, ""));
        match key {
            "SF" => file = show_path(value),
            "FN" => names.extend(
                value
                    .split_once(',')
                    .map(|(l, n)| (n.to_string(), l.to_string())),
            ),
            "FNDA" => count_function(&mut functions, &file, &names, value),
            "DA" => count_line(&mut lines, &file, value),
            _ => {}
        }
    }
    (lines, functions)
}

fn count_line(lines: &mut Report, file: &str, value: &str) {
    let mut parts = value.split(',');
    let (line, hits) = (parts.next().unwrap_or("0"), parts.next().unwrap_or("0"));
    lines.total += 1;
    if hits == "0" {
        lines.missed.push(format!("{file}:{line}: line not run"));
    }
}

fn count_function(functions: &mut Report, file: &str, names: &[(String, String)], value: &str) {
    let (hits, name) = value.split_once(',').unwrap_or(("0", value));
    functions.total += 1;
    if hits == "0" {
        let line = names
            .iter()
            .find(|(n, _)| n == name)
            .map_or("0", |(_, l)| l.as_str());
        let name = format!("{:#}", rustc_demangle::demangle(name));
        functions
            .missed
            .push(format!("{file}:{line}: function {name} not run"));
    }
}

fn parse_branches(json: &Value) -> Report {
    let mut report = Report::default();
    let files = json["data"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| d["files"].as_array().into_iter().flatten());
    for file in files {
        let name = show_path(file["filename"].as_str().unwrap_or(""));
        for branch in file["branches"].as_array().into_iter().flatten() {
            count_branch(&mut report, &name, branch);
        }
    }
    report
}

fn count_branch(report: &mut Report, file: &str, branch: &Value) {
    let number = |index: usize| branch[index].as_u64().unwrap_or(0);
    for (side, hits) in [("true", number(4)), ("false", number(5))] {
        report.total += 1;
        if hits == 0 {
            report
                .missed
                .push(format!("{file}:{}: branch {side} side not run", number(0)));
        }
    }
}

fn read(path: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|error| format!("cannot read {path}: {error}"))
}

fn measure(args: &Args) -> Result<[(&'static str, Report); 3], String> {
    let (lines, functions) = parse_lcov(&read(&args.lcov)?);
    let json = serde_json::from_str(&read(&args.json)?)
        .map_err(|error| format!("{}: {error}", args.json))?;
    Ok([
        ("lines", lines),
        ("functions", functions),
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
