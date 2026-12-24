use xd_source_s3::{S3Remote, address};

fn remote(endpoint: Option<&str>) -> S3Remote {
    S3Remote {
        endpoint: endpoint.map(str::to_owned),
        region: "eu-west-1".to_owned(),
        bucket: "photos".to_owned(),
    }
}

#[test]
fn amazon_has_the_bucket_in_the_name_of_the_host() {
    let url = address(&remote(None), "2024/a b.jpg");
    assert_eq!(
        url.as_str(),
        "https://photos.s3.eu-west-1.amazonaws.com/2024/a%20b.jpg"
    );
}

#[test]
fn another_server_has_the_bucket_in_the_path() {
    let url = address(&remote(Some("minio.local:9000")), "a/b");
    assert_eq!(url.as_str(), "https://minio.local:9000/photos/a/b");
    let plain = address(&remote(Some("http://127.0.0.1:9000/")), "k");
    assert_eq!(plain.as_str(), "http://127.0.0.1:9000/photos/k");
}

#[test]
fn a_key_with_special_characters_is_written_in_full() {
    let url = address(&remote(None), "a+b&c=d?e#f%g");
    assert_eq!(url.path(), "/a%2Bb%26c%3Dd%3Fe%23f%25g");
}

#[test]
fn an_endpoint_that_is_no_address_leads_nowhere() {
    let url = address(&remote(Some("bad host")), "k");
    assert_eq!(url.as_str(), "https://s3.invalid/");
}
