//! The fake server as a program, for the tests that are written in another language.
//!
//! `fake-server PATH BYTES` serves the file `PATH` of `BYTES` bytes, prints its address (for
//! example `http://127.0.0.1:41233`) as the first line and runs until it is killed.
use std::io::Write;

use xd_test_kit::FakeServer;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut words = std::env::args().skip(1);
    let path = words.next().expect("a path such as /a.bin");
    let bytes: u64 = words
        .next()
        .and_then(|word| word.parse().ok())
        .expect("a size in bytes");
    let server = FakeServer::start(7).await;
    server.file(&path, bytes);
    println!("{}", server.url);
    std::io::stdout().flush().expect("print the address");
    std::future::pending::<()>().await;
}
