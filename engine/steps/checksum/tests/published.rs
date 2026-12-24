use url::Url;
use xd_step_checksum::published::{candidates, find};

const SUM: &str = "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae";
const OTHER: &str = "fcde2b2edba56bf408601fb721fe9b5c338d10ee429ea04fae5511b68fbf8fb9";

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

fn names(link: &str) -> Vec<String> {
    candidates(&url(link)).iter().map(Url::to_string).collect()
}

#[test]
fn test_candidates_are_in_the_same_folder_in_order() {
    assert_eq!(
        names("https://example.com/pub/ubuntu.iso"),
        [
            "https://example.com/pub/ubuntu.iso.sha256",
            "https://example.com/pub/SHA256SUMS",
            "https://example.com/pub/sha256sum.txt",
            "https://example.com/pub/CHECKSUMS",
        ]
    );
}

#[test]
fn test_candidates_drop_query_and_fragment() {
    assert_eq!(
        names("https://example.com/a/b.zip?token=1#top")[..2],
        [
            "https://example.com/a/b.zip.sha256",
            "https://example.com/a/SHA256SUMS"
        ]
    );
}

#[test]
fn test_candidates_without_a_file_name_skip_the_sha256_of_the_file() {
    assert_eq!(
        names("https://example.com/pub/"),
        [
            "https://example.com/pub/SHA256SUMS",
            "https://example.com/pub/sha256sum.txt",
            "https://example.com/pub/CHECKSUMS",
        ]
    );
}

#[test]
fn test_candidates_of_a_link_without_a_path_are_empty() {
    assert!(candidates(&url("mailto:a@example.com")).is_empty());
}

#[test]
fn test_find_in_the_two_space_form() {
    let text = format!("{OTHER}  other.iso\n{SUM}  ubuntu.iso\n");
    assert_eq!(find(&text, "ubuntu.iso").as_deref(), Some(SUM));
}

#[test]
fn test_find_in_the_binary_form() {
    let text = format!("{SUM} *ubuntu.iso\r\n");
    assert_eq!(find(&text, "ubuntu.iso").as_deref(), Some(SUM));
}

#[test]
fn test_find_in_the_bsd_form() {
    let text = format!("SHA256 (ubuntu.iso) = {SUM}\n");
    assert_eq!(find(&text, "ubuntu.iso").as_deref(), Some(SUM));
}

#[test]
fn test_find_lowercases_the_sum() {
    let text = format!("{}  ubuntu.iso", SUM.to_uppercase());
    assert_eq!(find(&text, "ubuntu.iso").as_deref(), Some(SUM));
}

#[test]
fn test_find_ignores_a_dot_slash_before_the_name() {
    let text = format!("{SUM}  ./ubuntu.iso");
    assert_eq!(find(&text, "ubuntu.iso").as_deref(), Some(SUM));
}

#[test]
fn test_find_in_a_file_with_only_the_sum() {
    assert_eq!(
        find(&format!("{SUM}\n"), "ubuntu.iso").as_deref(),
        Some(SUM)
    );
}

// AC2: a list that does not name the download claims nothing.
#[test]
fn test_find_without_the_name_gives_nothing() {
    let text = format!("{SUM}  debian.iso\nSHA256 (fedora.iso) = {OTHER}\n");
    assert_eq!(find(&text, "ubuntu.iso"), None);
}

#[test]
fn test_find_does_not_match_a_part_of_the_name() {
    let text = format!("{SUM}  my-ubuntu.iso\n{SUM}  ubuntu.iso.torrent\n");
    assert_eq!(find(&text, "ubuntu.iso"), None);
}

#[test]
fn test_find_rejects_a_sum_that_is_not_a_sha256() {
    assert_eq!(find("abc123  ubuntu.iso", "ubuntu.iso"), None);
    let not_hex = "g".repeat(64);
    assert_eq!(find(&format!("{not_hex}  ubuntu.iso"), "ubuntu.iso"), None);
    assert_eq!(find("SHA256 (ubuntu.iso) = abc", "ubuntu.iso"), None);
    assert_eq!(find("abc", "ubuntu.iso"), None);
}

#[test]
fn test_find_ignores_other_lines() {
    let text = format!("# comment\n\nSHA256 ubuntu.iso\nMD5 (ubuntu.iso) = {SUM}\n{SUM}\n");
    // the last line is a bare sum on its own line of a longer list: not the only-sum form
    assert_eq!(find(&text, "ubuntu.iso"), None);
}

#[test]
fn test_find_in_empty_text() {
    assert_eq!(find("", "ubuntu.iso"), None);
}
