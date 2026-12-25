use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    xd_browser_host::start(&args, &|name| std::env::var(name).ok())
}
