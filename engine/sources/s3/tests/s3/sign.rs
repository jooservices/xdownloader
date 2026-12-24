//! The signature equals the examples of Amazon.
use url::Url;
use xd_core::control::Secret;
use xd_source_s3::{sign, sign_for};

fn header<'a>(headers: &'a [(String, String)], name: &str) -> &'a str {
    headers
        .iter()
        .find(|(key, _)| key == name)
        .map_or("", |(_, value)| value.as_str())
}

fn example_secret() -> Secret {
    Secret("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".to_owned())
}

#[test]
fn matches_the_example_get_vanilla_of_amazon() {
    let link = Url::parse("https://example.amazonaws.com/").unwrap();
    let secret = Secret("wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_owned());
    let mut headers = Vec::new();
    sign_for(
        "service",
        "GET",
        &link,
        &mut headers,
        ("AKIDEXAMPLE", &secret),
        "us-east-1",
        1_440_938_160,
    );
    assert_eq!(header(&headers, "x-amz-date"), "20150830T123600Z");
    assert_eq!(header(&headers, "host"), "example.amazonaws.com");
    assert_eq!(
        header(&headers, "authorization"),
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, \
         SignedHeaders=host;x-amz-date, \
         Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
    );
}

fn signature_of(link: &str, headers: &mut Vec<(String, String)>) -> String {
    let link = Url::parse(link).unwrap();
    sign(
        "GET",
        &link,
        headers,
        "AKIAIOSFODNN7EXAMPLE",
        &example_secret(),
        "us-east-1",
        1_369_353_600,
    );
    let value = header(headers, "authorization");
    value.rsplit("Signature=").next().unwrap().to_owned()
}

#[test]
fn matches_the_example_get_object_with_a_range() {
    let mut headers = vec![("Range".to_owned(), "bytes=0-9".to_owned())];
    let signature = signature_of(
        "https://examplebucket.s3.amazonaws.com/test.txt",
        &mut headers,
    );
    assert_eq!(
        signature,
        "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
    );
    assert!(
        header(&headers, "authorization")
            .contains("SignedHeaders=host;range;x-amz-content-sha256;x-amz-date,")
    );
    assert!(header(&headers, "authorization").starts_with(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request,"
    ));
}

#[test]
fn matches_the_example_of_a_list_with_a_query() {
    let mut headers = Vec::new();
    let signature = signature_of(
        "https://examplebucket.s3.amazonaws.com/?max-keys=2&prefix=J",
        &mut headers,
    );
    assert_eq!(
        signature,
        "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7"
    );
}

#[test]
fn matches_the_example_of_a_query_without_a_value() {
    let mut headers = Vec::new();
    let signature = signature_of(
        "https://examplebucket.s3.amazonaws.com/?lifecycle",
        &mut headers,
    );
    assert_eq!(
        signature,
        "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543"
    );
}

#[test]
fn writes_the_path_and_the_port_in_one_form() {
    let mut first = vec![("X-Name".to_owned(), "  two   words ".to_owned())];
    let mut second = vec![("x-name".to_owned(), "two words".to_owned())];
    let one = signature_of("http://127.0.0.1:9000/b/a%20b/%C3%A9", &mut first);
    let two = signature_of("http://127.0.0.1:9000/b/a b/é", &mut second);
    assert_eq!(one, two);
    assert_eq!(header(&first, "host"), "127.0.0.1:9000");
}

#[test]
fn signs_with_a_secret_longer_than_a_block_and_at_the_start_of_time() {
    let link = Url::parse("https://b.s3.amazonaws.com/k").unwrap();
    let secret = Secret("s".repeat(100));
    let mut headers = Vec::new();
    sign("GET", &link, &mut headers, "id", &secret, "eu-west-1", 0);
    assert_eq!(header(&headers, "x-amz-date"), "19700101T000000Z");
    assert!(header(&headers, "authorization").contains("/19700101/eu-west-1/s3/aws4_request"));
}

#[test]
fn counts_a_day_before_1970() {
    let link = Url::parse("https://b.s3.amazonaws.com/k").unwrap();
    let mut headers = Vec::new();
    sign("GET", &link, &mut headers, "id", &example_secret(), "r", -1);
    assert_eq!(header(&headers, "x-amz-date"), "19691231T235959Z");
}
