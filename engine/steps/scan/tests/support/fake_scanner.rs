//! Stands in for a virus scanner in the tests: says a text and ends with a code, or sleeps.
use std::{env, process::ExitCode, thread, time::Duration};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["sleep"] => {
            thread::sleep(Duration::from_secs(60));
            ExitCode::SUCCESS
        }
        ["say", text, code] => {
            println!("{text}");
            ExitCode::from(code.parse::<u8>().unwrap_or(99))
        }
        _ => ExitCode::from(98),
    }
}
