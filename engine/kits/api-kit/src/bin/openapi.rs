//! Prints the description of the API, or checks it against the approved file.

use std::process::ExitCode;
use std::sync::Arc;

use xd_api_kit::{Live, ProgressHub};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The routes that live in this crate; the modules add theirs where they are assembled.
    let routes = vec![Live::new(Arc::new(ProgressHub::new())).routes()];
    let code = xd_api_kit::run(
        &args,
        routes,
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    );
    ExitCode::from(code)
}
