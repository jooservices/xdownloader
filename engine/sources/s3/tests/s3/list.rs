use crate::common::{CREDENTIAL, Mini, TcpLane, reply, source};
use xd_core::source::SourceError;
use xd_net_kit::{Listing, PAGE};

const ROOT: &str = "s3://examplebucket/";

fn listing(parts: &str, truncated: bool) -> String {
    format!(
        "<?xml version=\"1.0\"?><ListBucketResult><Name>examplebucket</Name><Prefix></Prefix>\
         <IsTruncated>{truncated}</IsTruncated>{parts}</ListBucketResult>"
    )
}

fn file(key: &str, size: &str, date: &str) -> String {
    format!(
        "<Contents><Key>{key}</Key><LastModified>{date}</LastModified><Size>{size}</Size></Contents>"
    )
}

fn query_of(server: &Mini) -> String {
    server.first_line(0).split(' ').nth(1).unwrap().to_owned()
}

#[tokio::test]
async fn a_folder_has_files_and_folders_in_the_order_of_their_paths() {
    let parts = format!(
        "{}{}{}{}<CommonPrefixes><Prefix>docs/archive/</Prefix></CommonPrefixes>\
         <CommonPrefixes><Prefix></Prefix></CommonPrefixes>",
        file("docs/", "0", "2024-01-02T03:04:05.000Z"),
        file("docs/b &amp; c.txt", "12", "2024-01-02T03:04:05.678Z"),
        file("docs/a.txt", "3", "2024-01-02T03:04:05Z"),
        file("docs/odd.txt", "x", "yesterday"),
    );
    let server = Mini::start(vec![reply(200, &[], &listing(&parts, false))]).await;
    let (entries, next) = source(Ok(CREDENTIAL))
        .list(&server.request(ROOT, true), "/docs", None, &TcpLane)
        .await
        .unwrap();
    assert_eq!(next, None);
    let shown: Vec<(&str, &str, bool)> = entries
        .iter()
        .map(|e| (e.name.as_str(), e.path.as_str(), e.folder))
        .collect();
    assert_eq!(
        shown,
        vec![
            ("", "", true),
            ("a.txt", "docs/a.txt", false),
            ("archive", "docs/archive/", true),
            ("b & c.txt", "docs/b & c.txt", false),
            ("odd.txt", "docs/odd.txt", false),
        ]
    );
    assert_eq!(entries[1].size, Some(3));
    assert_eq!(entries[1].modified, Some(1_704_164_645_000));
    assert_eq!(entries[3].modified, Some(1_704_164_645_678));
    assert_eq!((entries[4].size, entries[4].modified), (None, None));
    let query = query_of(&server);
    assert!(query.starts_with("/examplebucket/?"));
    for part in [
        "list-type=2",
        "delimiter=%2F",
        "prefix=docs%2F",
        &format!("max-keys={}", PAGE + 1),
    ] {
        assert!(query.contains(part), "{query}");
    }
    assert!(!query.contains("start-after"));
    assert!(server.header(0, "authorization").is_some());
}

#[tokio::test]
async fn the_root_has_no_prefix_and_a_page_ends_with_a_cursor() {
    let parts: String = (0..=PAGE)
        .map(|n| file(&format!("f{n:04}"), "1", "2024-01-02T03:04:05Z"))
        .collect();
    let server = Mini::start(vec![reply(200, &[], &listing(&parts, true))]).await;
    let (entries, next) = source(Ok(CREDENTIAL))
        .list(&server.request(ROOT, false), "", None, &TcpLane)
        .await
        .unwrap();
    assert_eq!(entries.len(), PAGE);
    assert_eq!(next.as_deref(), Some(format!("f{:04}", PAGE - 1).as_str()));
    assert!(!query_of(&server).contains("prefix"));
    assert_eq!(server.header(0, "authorization"), None);
}

#[tokio::test]
async fn a_page_goes_on_after_the_cursor_even_when_it_is_a_folder() {
    let server = Mini::start(vec![reply(
        200,
        &[],
        &listing(&file("b.txt", "1", "2024-01-02T03:04:05Z"), false),
    )])
    .await;
    let s3 = source(Ok(CREDENTIAL));
    let (entries, next) = s3
        .list(&server.request(ROOT, true), "x/", Some("x/a.txt"), &TcpLane)
        .await
        .unwrap();
    assert_eq!((entries.len(), next), (1, None));
    assert!(query_of(&server).contains("start-after=x%2Fa.txt"));
    s3.list(&server.request(ROOT, true), "x", Some("x/dir/"), &TcpLane)
        .await
        .unwrap();
    let after_folder = server.first_line(1);
    assert!(
        after_folder.contains("start-after=x%2Fdir%2F%F4%8F%BF%BF"),
        "{after_folder}"
    );
}

#[tokio::test]
async fn a_truncated_answer_without_entries_has_no_cursor() {
    let server = Mini::start(vec![reply(200, &[], &listing("", true))]).await;
    let (entries, next) = source(Ok(CREDENTIAL))
        .list(&server.request(ROOT, true), "", None, &TcpLane)
        .await
        .unwrap();
    assert!(entries.is_empty());
    assert_eq!(next, None);
}

#[tokio::test]
async fn a_folder_that_may_not_be_read_is_denied() {
    let server = Mini::start(vec![reply(
        403,
        &[],
        "<Error><Code>AccessDenied</Code></Error>",
    )])
    .await;
    let error = source(Ok(CREDENTIAL))
        .list(&server.request(ROOT, true), "private", None, &TcpLane)
        .await
        .err()
        .unwrap();
    let SourceError::Permanent(failure) = error else {
        panic!("not permanent");
    };
    assert_eq!(failure.code, "remote.denied");
}

#[tokio::test]
async fn a_listing_needs_a_remote_and_a_body_that_arrives() {
    let server = Mini::start(vec![reply(200, &[], "")]).await;
    let mut request = server.request(ROOT, true);
    request.options.clear();
    let error = source(Ok(CREDENTIAL))
        .list(&request, "", None, &TcpLane)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, SourceError::Permanent(_)));
    let cut = b"HTTP/1.1 200 Fake\r\nContent-Length: 50\r\nConnection: close\r\n\r\n<List".to_vec();
    let server = Mini::start(vec![cut]).await;
    let error = source(Ok(CREDENTIAL))
        .list(&server.request(ROOT, true), "", None, &TcpLane)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, SourceError::Transient { .. }));
}

#[tokio::test]
async fn dates_that_are_not_iso_are_left_out_and_a_cut_tag_ends_the_answer() {
    let dates = [
        "2024/01/02T03:04:05Z",
        "2024-01-02T03:04:055Z",
        "2024-01-02T03:04:05.1x",
        "2024-01-02T03:04:05.5Z",
        "2024-13-02T03:04:05Z",
        "2024-00-02T03:04:05Z",
        "2024-03-01T00:00:00Z",
        "2023-03-01T00:00:00Z",
    ];
    let parts: String = dates
        .iter()
        .enumerate()
        .map(|(n, date)| file(&format!("k{n}"), "1", date))
        .collect::<String>()
        + "<Contents><Key>cut";
    let server = Mini::start(vec![reply(200, &[], &listing(&parts, false))]).await;
    let (entries, _) = source(Ok(CREDENTIAL))
        .list(&server.request(ROOT, true), "", None, &TcpLane)
        .await
        .unwrap();
    let modified: Vec<Option<i64>> = entries.iter().map(|e| e.modified).collect();
    assert_eq!(
        modified,
        vec![
            None,
            None,
            None,
            Some(1_704_164_645_500),
            Some(1733108645000),
            Some(1704164645000),
            Some(1709251200000),
            Some(1677628800000)
        ]
    );
}

#[tokio::test]
async fn the_default_clock_signs_with_the_present() {
    let server = Mini::start(vec![reply(200, &[], &listing("", false))]).await;
    let s3 = xd_source_s3::S3::new(std::sync::Arc::new(crate::common::Vault(Ok(CREDENTIAL))));
    s3.list(&server.request(ROOT, true), "", None, &TcpLane)
        .await
        .unwrap();
    let stamp = server.header(0, "x-amz-date").unwrap();
    assert!(stamp.starts_with("20") && stamp.ends_with('Z') && stamp.len() == 16);
}
