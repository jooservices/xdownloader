//! Fetch a URL with a plain rustls client (reqwest) and print how the body arrived.
//! Usage: plain-trial <url> [ca.pem]
use futures_util::StreamExt;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let url = args.next().expect("url");
    let mut builder = reqwest::Client::builder();
    if let Some(ca) = args.next() {
        let pem = std::fs::read(ca).expect("ca file");
        builder = builder.add_root_certificate(reqwest::Certificate::from_pem(&pem).expect("pem"));
    }
    let client = builder.build().expect("client");
    let response = match client.get(&url).send().await {
        Ok(response) => response,
        Err(error) => {
            println!("result=refused error={error:?}");
            std::process::exit(2);
        }
    };
    println!("status={} version={:?}", response.status(), response.version());
    let mut stream = response.bytes_stream();
    let (mut chunks, mut bytes) = (0u64, 0u64);
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.expect("chunk");
        chunks += 1;
        bytes += chunk.len() as u64;
    }
    println!("result=ok chunks={chunks} bytes={bytes}");
}
