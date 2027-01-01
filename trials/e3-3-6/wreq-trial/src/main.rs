//! Fetch a URL with wreq impersonating Chrome and print how the body arrived.
//! Usage: [WREQ_EMULATION=chrome142] wreq-trial <url> [ca.pem]   (default profile: Chrome131)
use futures_util::StreamExt;
use wreq::Client;
use wreq_util::Emulation;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let url = args.next().expect("url");
    let profile = match std::env::var("WREQ_EMULATION").as_deref() {
        Ok("chrome142") => Emulation::Chrome142,
        _ => Emulation::Chrome131,
    };
    let mut builder = Client::builder().emulation(profile);
    if let Some(ca) = args.next() {
        let pem = std::fs::read(ca).expect("ca file");
        let cert = wreq::tls::trust::CertStore::from_pem_stack(pem).expect("store");
        builder = builder.tls_cert_store(cert);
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
