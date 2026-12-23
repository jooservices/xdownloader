//! The signal that ends the engine: Ctrl+C and SIGTERM, on Windows Ctrl+C, Ctrl+Break and the close of the console.
use tokio::sync::watch;
use xd_runtime::Stop;

#[cfg(unix)]
async fn signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM can be watched");
    let mut int = signal(SignalKind::interrupt()).expect("SIGINT can be watched");
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
}

#[cfg(windows)]
async fn signal() {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, ctrl_shutdown};
    let mut c = ctrl_c().expect("Ctrl+C can be watched");
    let mut brk = ctrl_break().expect("Ctrl+Break can be watched");
    let mut close = ctrl_close().expect("the console close can be watched");
    let mut shutdown = ctrl_shutdown().expect("the shutdown can be watched");
    tokio::select! {
        _ = c.recv() => {}
        _ = brk.recv() => {}
        _ = close.recv() => {}
        _ = shutdown.recv() => {}
    }
}

/// A [`Stop`] that fires when the system asks the program to end.
pub fn on_signal() -> Stop {
    let (tx, rx) = watch::channel(false);
    tokio::spawn(async move {
        signal().await;
        let _ = tx.send(true);
    });
    Stop(rx)
}
