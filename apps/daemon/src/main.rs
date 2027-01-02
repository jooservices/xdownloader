//! The engine program: runs in the background; starting it again opens the Web UI of the one that runs.
mod args;
mod stop;

use std::io::Write;
use std::process::ExitCode;

use xd_runtime::http::Listen;
use xd_runtime::{Host, Options, StartError, Stop, address, home_dir, open_browser, run, show};

fn environment(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The keys of `XDL_RULE_KEYS`, separated by `;`; empty or missing: none.
fn rule_keys(value: Option<String>) -> Vec<String> {
    value
        .iter()
        .flat_map(|text| text.split(';'))
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
        .collect()
}

fn options(args: &args::Args) -> Options {
    Options {
        home: args
            .home
            .clone()
            .unwrap_or_else(|| home_dir(Host::current(), &environment)),
        port: args.port,
        open_browser: !args.no_browser,
        web_dir: args.web_dir.clone(),
        listen: args.listen.map(|address| Listen {
            address,
            allow_remote: args.allow_remote,
        }),
        rule_keys: rule_keys(environment("XDL_RULE_KEYS")),
    }
}

/// Starts the engine, or finds the one that runs; returns the exit code.
async fn start(args: &args::Args, stop: Stop, out: &mut impl Write, err: &mut impl Write) -> u8 {
    let options = options(args);
    let home = show(&options.home);
    let Err(error) = run(options, stop).await else {
        return 0;
    };
    match error {
        StartError::AlreadyRunning { port } if port != 0 && !args.no_browser => {
            let _ = writeln!(out, "xDownloader is already running: {}", address(port));
            let system = xd_runtime::system_os();
            open_browser(&*system, port)
                .err()
                .into_iter()
                .for_each(|code| {
                    let _ = writeln!(
                        err,
                        "the browser could not be opened ({code}); open the address above"
                    );
                });
            0
        }
        other => {
            let _ = writeln!(err, "{other} (home folder {home})");
            other.exit_code()
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let args = match args::parse(&words) {
        Ok(args) => args,
        Err(text) => {
            eprintln!("{text}");
            return ExitCode::from(2);
        }
    };
    let code = start(
        &args,
        stop::on_signal(),
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    )
    .await;
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::rule_keys;

    #[test]
    fn keys_are_split_at_semicolons_and_empty_means_none() {
        assert!(rule_keys(None).is_empty());
        assert!(rule_keys(Some(String::new())).is_empty());
        assert!(rule_keys(Some(" ; ;".into())).is_empty());
        let keys = rule_keys(Some("one; two ;;three".into()));
        assert_eq!(keys, ["one", "two", "three"]);
    }
}
