use url::Url;
use xd_net_kit::ListedEntry;
use xd_source_webdav::read_multistatus;

fn base() -> Url {
    Url::parse("http://nas:8080/dav/").unwrap()
}

fn read(xml: &str) -> Vec<ListedEntry> {
    read_multistatus(xml, &base()).unwrap()
}

fn wrap(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><!-- c --><d:multistatus xmlns:d=\"DAV:\" xmlns:oc=\"x\">{body}</d:multistatus>"
    )
}

const NEXTCLOUD: &str = r#"
<d:response>
  <d:href>/dav/</d:href>
  <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop>
  <d:status>HTTP/1.1 200 OK</d:status></d:propstat>
  <d:propstat><d:prop><d:getcontentlength/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>
</d:response>
<d:response>
  <d:href>/dav/Photos/</d:href>
  <d:propstat><d:prop>
    <d:getlastmodified>Tue, 02 Jan 2024 03:04:05 GMT</d:getlastmodified>
    <d:resourcetype><d:collection/></d:resourcetype>
    <d:getcontentlength>4096</d:getcontentlength>
  </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
</d:response>
<d:response>
  <d:href>/dav/my%20file.txt</d:href>
  <d:propstat><d:prop>
    <d:getlastmodified>Tue, 02 Jan 2024 03:04:05 GMT</d:getlastmodified>
    <d:getcontentlength>1234</d:getcontentlength>
    <d:resourcetype/>
    <oc:size>9</oc:size>
  </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
</d:response>"#;

fn entry(path: &str, folder: bool, size: Option<u64>, modified: Option<i64>) -> ListedEntry {
    ListedEntry {
        name: path.rsplit('/').next().unwrap().to_owned(),
        path: path.to_owned(),
        folder,
        size,
        modified,
    }
}

#[test]
fn a_nextcloud_answer_gives_the_folder_itself_a_folder_and_a_file() {
    let entries = read(&wrap(NEXTCLOUD));
    let at = Some(1_704_164_645_000);
    assert_eq!(
        entries,
        [
            entry("/dav", true, None, None),
            entry("/dav/Photos", true, None, at),
            entry("/dav/my file.txt", false, Some(1234), at),
        ]
    );
}

#[test]
fn names_have_any_prefix_or_none() {
    let xml = r#"<multistatus xmlns="DAV:"><response><href>a.txt</href><propstat><prop>
        <getcontentlength>5</getcontentlength></prop><status>HTTP/1.1 200 OK</status></propstat>
        </response></multistatus>"#;
    assert_eq!(read(xml), [entry("/dav/a.txt", false, Some(5), None)]);
    let upper = xml
        .replace("multistatus", "D:multistatus")
        .replace("response", "D:response");
    assert_eq!(read(&upper), [entry("/dav/a.txt", false, Some(5), None)]);
}

#[test]
fn an_address_may_be_whole_and_may_hold_entities() {
    let xml = wrap(
        "<d:response><d:href>http://other:1/dav/a&amp;b&#65;&lt;&gt;&quot;&apos;</d:href></d:response>",
    );
    assert_eq!(read(&xml), [entry("/dav/a&bA<>\"'", false, None, None)]);
}

#[test]
fn an_entity_that_is_not_known_is_a_bad_response() {
    for href in ["&nope;", "&#0;"] {
        let xml = wrap(&format!("<d:response><d:href>{href}</d:href></d:response>"));
        let error = read_multistatus(&xml, &base()).unwrap_err();
        assert_eq!(error.code, "source.bad_response");
    }
}

#[test]
fn what_a_propstat_without_200_says_is_not_taken() {
    let xml = wrap(
        "<d:response><d:href>a</d:href><d:propstat><d:prop><d:getcontentlength>7</d:getcontentlength></d:prop>\
         <d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>\
         <d:propstat><d:prop><d:getcontentlength>8</d:getcontentlength></d:prop><d:status>nonsense</d:status></d:propstat></d:response>",
    );
    assert_eq!(read(&xml), [entry("/dav/a", false, None, None)]);
}

#[test]
fn two_propstats_with_200_are_put_together() {
    let xml = wrap(
        "<d:response><d:href>a</d:href>\
         <d:propstat><d:prop><d:getcontentlength>7</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>\
         <d:propstat><d:prop><d:getlastmodified>Tue, 02 Jan 2024 03:04:05 GMT</d:getlastmodified></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>\
         <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>\
         </d:response>",
    );
    assert_eq!(
        read(&xml),
        [entry("/dav/a", true, None, Some(1_704_164_645_000))]
    );
    let file = wrap(
        "<d:response><d:href>a</d:href>\
         <d:propstat><d:prop><d:getcontentlength>7</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>\
         <d:propstat><d:prop><d:getcontentlength>9</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>\
         </d:response>",
    );
    assert_eq!(read(&file), [entry("/dav/a", false, Some(9), None)]);
}

#[test]
fn a_size_or_date_that_makes_no_sense_is_left_out() {
    for (size, date) in [("many", "yesterday"), ("", "Fri, 01 Jan 1960 00:00:00 GMT")] {
        let xml = wrap(&format!(
            "<d:response><d:href>a</d:href><d:propstat><d:prop><d:getcontentlength>{size}</d:getcontentlength>\
             <d:getlastmodified>{date}</d:getlastmodified></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
        ));
        assert_eq!(read(&xml), [entry("/dav/a", false, None, None)]);
    }
}

#[test]
fn an_empty_response_is_the_folder_and_an_empty_answer_has_no_entries() {
    assert_eq!(
        read(&wrap("<d:response/>")),
        [entry("/dav", false, None, None)]
    );
    assert!(read("").is_empty());
}

#[test]
fn xml_that_is_broken_or_a_link_that_cannot_be_joined_is_a_bad_response() {
    for xml in [
        "<a></b>".to_owned(),
        wrap("<d:response><d:href>http://[::1</d:href></d:response>"),
    ] {
        let error = read_multistatus(&xml, &base()).unwrap_err();
        assert_eq!(error.code, "source.bad_response");
    }
}
