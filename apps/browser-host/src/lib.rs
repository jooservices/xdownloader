//! The browser host: the program that the browser starts for the extension. The extension cannot
//! read files or start programs; the host does both. It starts the engine when it does not run,
//! sends the calls of the extension to the API and passes the events back. The extension never
//! sees the key of the engine.
pub mod engine;
pub mod frame;
pub mod install;
pub mod message;
pub mod place;
pub mod register;
pub mod session;

use std::path::PathBuf;
use std::process::ExitCode;

use engine::{Engine, START_LIMIT};
use place::{Env, Host};

/// The engine program: `XDL_ENGINE`, else `xdownloader` beside this program.
fn program(env: Env<'_>) -> PathBuf {
    let name = format!("xdownloader{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap_or_default();
    env("XDL_ENGINE").map_or_else(|| exe.with_file_name(name), PathBuf::from)
}

/// What the program does: `register` writes the registrations; `sandbox` says whether a confined
/// browser can use them; anything else (the browser passes the origin of the extension) is a
/// session on stdin and stdout.
pub fn start(args: &[String], env: Env<'_>) -> ExitCode {
    if args.first().is_some_and(|word| word == "sandbox") {
        let home = place::user_home(Host::current(), env);
        let exe = std::env::current_exe().unwrap_or_default();
        return install::sandbox_command(&args[1..], &home, &exe);
    }
    let host = Host::current();
    let home = place::home_dir(host, env);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    if args.first().is_some_and(|word| word == "register") {
        let exe = std::env::current_exe().unwrap_or_default();
        return register::run(&args[1..], host, env, &home, &exe);
    }
    let engine = Engine::new(home, program(env), START_LIMIT);
    let done = runtime.block_on(session::run(
        tokio::io::stdin(),
        tokio::io::stdout(),
        engine,
    ));
    if done.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
