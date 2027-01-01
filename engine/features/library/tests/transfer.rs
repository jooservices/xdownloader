//! Export and import of the download list: the file, its reader and its writers.
//!
//! AC1: what is written is read back equal (links, folders, names, plans).
//! AC2: a file of a newer version is refused with `import.newer` before anything is read.

use std::collections::HashSet;

use xd_core::control::Plan;
use xd_feature_library::{
    ListFile, ListItem, Row, VERSION, duplicate_flags, inspect, read, write_csv, write_json,
};

const LIMIT: usize = 10_000;

fn item(url: &str, folder: &str, name: Option<&str>, plan: Plan) -> ListItem {
    ListItem {
        url: url.to_owned(),
        folder: folder.to_owned(),
        name: name.map(str::to_owned),
        plan,
    }
}

fn limits() -> Vec<ListItem> {
    vec![
        item(
            "https://a.example/one.zip",
            "Work/Tools",
            Some("one, the \"first\".zip"),
            Plan {
                connections: Some(8),
                bytes_per_sec: Some(500_000),
                queue: Some("night".into()),
                priority: 1,
            },
        ),
        item(
            "https://b.example/two.iso",
            "Work/Tools",
            None,
            Plan::default(),
        ),
        item(
            "https://c.example/three.bin?x=1,2",
            "",
            Some("ba ba.bin"),
            Plan {
                priority: -1,
                ..Plan::default()
            },
        ),
    ]
}

fn rows(items: &[ListItem]) -> Vec<Row> {
    items
        .iter()
        .map(|item| Row {
            item: item.clone(),
            size: Some(1_000),
            state: "completed".into(),
            added_at: "2027-01-01T00:00:00.000Z".into(),
        })
        .collect()
}

#[test]
fn ac1_a_list_written_as_json_is_read_back_equal() {
    let items = limits();
    let text = write_json(&items);
    let back = read(&text).expect("read back");
    assert_eq!(
        back,
        ListFile {
            version: VERSION,
            items
        }
    );
}

#[test]
fn ac1_a_list_written_as_csv_is_read_back_with_links_folders_and_names() {
    let items = limits();
    let text = write_csv(&rows(&items));
    assert!(
        text.starts_with("url,folder,name,size,state,added_at\n"),
        "{text}"
    );
    let back = read(&text).expect("read back");
    assert_eq!(back.version, VERSION);
    let plain: Vec<_> = items
        .iter()
        .map(|item| item_without_plan(item.clone()))
        .collect();
    assert_eq!(back.items, plain);
}

fn item_without_plan(mut item: ListItem) -> ListItem {
    item.plan = Plan::default();
    item
}

#[test]
fn ac2_a_file_of_version_2_is_newer_and_reads_nothing() {
    let text = r#"{"version": 2, "items": [{"url": "https://a/x", "anything": 1}], "more": true}"#;
    let failure = read(text).expect_err("newer");
    assert_eq!(failure.code, "import.newer");
    assert_eq!(failure.values["version"], "2");
    let also = inspect(text, LIMIT).map(|reading| reading.file);
    assert_eq!(also.expect_err("newer").code, "import.newer");
}

#[test]
fn ac2_a_newer_file_is_refused_even_when_its_items_look_different() {
    let failure = read(r#"{"version": 7, "items": "a new shape"}"#).expect_err("newer");
    assert_eq!(failure.code, "import.newer");
}

#[test]
fn a_file_that_is_not_a_list_is_invalid() {
    for text in [
        "{",
        "{}",
        r#"{"version": 0, "items": []}"#,
        r#"{"version": "1", "items": []}"#,
        r#"{"version": 1}"#,
        r#"{"version": 1, "items": {}}"#,
        "",
        "   \n# only a comment\n",
    ] {
        let failure = read(text).expect_err(text);
        assert_eq!(failure.code, "import.invalid", "{text}");
    }
}

#[test]
fn plain_text_has_one_link_per_line_and_reports_a_bad_line() {
    let text = "# my list\n\nhttps://a.example/1.bin\nhttps://a.example/b[1-2].bin\nxin chào\nhttps://a.example/3.bin\n";
    let reading = inspect(text, LIMIT).expect("text");
    let links: Vec<_> = reading
        .file
        .items
        .iter()
        .map(|item| item.url.as_str())
        .collect();
    assert_eq!(
        links,
        [
            "https://a.example/1.bin",
            "https://a.example/b1.bin",
            "https://a.example/b2.bin",
            "https://a.example/3.bin"
        ]
    );
    assert_eq!(reading.invalid, ["line 5: xin chào"]);
    assert_eq!(reading.places[0], "line 3");
    assert_eq!(reading.places[1], "line 4");
    assert_eq!(reading.places[2], "line 4");
    assert!(reading.not_supported.is_empty());
    assert!(
        reading
            .file
            .items
            .iter()
            .all(|item| item.plan == Plan::default())
    );
}

#[test]
fn a_range_past_the_limit_in_plain_text_is_too_many() {
    let failure = inspect("https://a/f[0-99].bin\n", 10).expect_err("too many");
    assert_eq!(failure.code, "batch.too_many");
    assert_eq!(failure.values["limit"], "10");
    let also = inspect("https://a/f[0-99999].bin\n", 10).expect_err("too many");
    assert_eq!(also.code, "batch.too_many");
}

#[test]
fn fields_of_another_program_are_named_and_never_kept() {
    let text = r#"{
        "version": 1,
        "exported_by": "other",
        "items": [
            {"url": "https://a/x.bin", "folder": "F", "name": null,
             "plan": {"connections": null, "bytes_per_sec": null, "queue": null, "priority": 0},
             "cookies": "SESSION=secret-value", "referer": "https://r"},
            {"url": "https://a/y.bin", "Cookie": "c=1"}
        ]
    }"#;
    let reading = inspect(text, LIMIT).expect("json");
    assert_eq!(reading.file.items.len(), 2);
    assert_eq!(
        reading.not_supported,
        ["Cookie", "cookies", "exported_by", "referer"]
    );
    let kept = format!("{:?}", reading.file);
    assert!(!kept.contains("secret-value"), "{kept}");
    assert_eq!(reading.file.items[1].folder, "");
}

#[test]
fn bad_items_of_json_are_listed_and_the_rest_is_read() {
    let text = r#"{"version": 1, "items": [
        {"url": "https://a/ok.bin", "folder": "", "name": "", "plan": null},
        "a string",
        {"folder": "F"},
        {"url": 5},
        {"url": "https://a/has space"},
        {"url": "https://a/f", "folder": 3},
        {"url": "https://a/g", "name": 3},
        {"url": "https://a/h", "plan": {"priority": 5}},
        {"url": "https://a/i", "plan": "fast"}
    ]}"#;
    let reading = inspect(text, LIMIT).expect("json");
    assert_eq!(reading.file.items.len(), 1);
    assert_eq!(reading.file.items[0].name, None);
    assert_eq!(reading.places, ["item 1"]);
    assert_eq!(
        reading.invalid,
        [
            "item 2: not an object",
            "item 3: no link",
            "item 4: no link",
            "item 5: https://a/has space",
            "item 6: folder",
            "item 7: name",
            "item 8: plan",
            "item 9: plan",
        ]
    );
}

#[test]
fn a_long_bad_line_is_cut() {
    let line = format!("{} b", "x".repeat(200));
    let reading = inspect(&format!("https://a/1\n{line}\n"), LIMIT).expect("text");
    assert_eq!(reading.invalid.len(), 1);
    assert!(
        reading.invalid[0].chars().count() < 100,
        "{}",
        reading.invalid[0]
    );
    assert!(reading.invalid[0].ends_with('…'));
}

#[test]
fn csv_keeps_quoted_commas_quotes_and_lines_and_names_unknown_columns() {
    let text = "\u{feff}URL, folder ,name,size,state,added_at,Referer\r\n\
https://a/1.bin,F,\"a, \"\"b\"\"\",10,queued,2027-01-01,https://r\r\n\
\r\n\
,F,nolink,1,queued,x,y\r\n\
https://a/2.bin,,\"two\nlines\",,,\r\n\
https://a/3.bin\r\n";
    let reading = inspect(text, LIMIT).expect("csv");
    let names: Vec<_> = reading.file.items.iter().map(|i| i.name.clone()).collect();
    assert_eq!(
        names,
        [
            Some("a, \"b\"".to_owned()),
            Some("two\nlines".to_owned()),
            None
        ]
    );
    assert_eq!(reading.file.items[0].folder, "F");
    assert_eq!(reading.places, ["line 2", "line 5", "line 7"]);
    assert_eq!(reading.invalid, ["line 4: no link"]);
    assert_eq!(reading.not_supported, ["Referer"]);
}

#[test]
fn csv_with_an_open_quote_is_invalid() {
    let failure = read("url,folder\nhttps://a/1,\"never closed\n").expect_err("open");
    assert_eq!(failure.code, "import.invalid");
}

#[test]
fn a_link_with_a_comma_in_plain_text_is_not_a_csv_header() {
    let reading = inspect("https://a/x,y.bin\nhttps://a/z.bin\n", LIMIT).expect("text");
    assert_eq!(reading.file.items.len(), 2);
    assert_eq!(reading.file.items[0].url, "https://a/x,y.bin");
}

#[test]
fn the_empty_list_is_a_valid_file() {
    let text = write_json(&[]);
    assert!(read(&text).expect("empty").items.is_empty());
    let csv = write_csv(&[]);
    assert!(read(&csv).expect("empty").items.is_empty());
}

#[test]
fn too_many_items_in_json_are_refused() {
    let items: Vec<ListItem> = (0..5)
        .map(|n| item(&format!("https://a/{n}"), "", None, Plan::default()))
        .collect();
    let failure = inspect(&write_json(&items), 4).expect_err("too many");
    assert_eq!(failure.code, "batch.too_many");
    let csv = write_csv(&rows(&items));
    assert_eq!(
        inspect(&csv, 4).expect_err("too many").code,
        "batch.too_many"
    );
}

#[test]
fn a_login_inside_a_link_is_not_written() {
    let items = vec![
        item(
            "https://user:pass@host.example:8443/a.bin?t=1",
            "",
            None,
            Plan::default(),
        ),
        item("ftp://me@host/a@b.bin", "", None, Plan::default()),
        item("https://host/p@th", "", None, Plan::default()),
        item("magnet:?xt=urn:btih:abc@d", "", None, Plan::default()),
    ];
    let json = write_json(&items);
    let csv = write_csv(&rows(&items));
    for text in [&json, &csv] {
        assert!(!text.contains("user:pass"), "{text}");
        assert!(!text.contains("me@"), "{text}");
    }
    let back = read(&json).expect("read").items;
    assert_eq!(back[0].url, "https://host.example:8443/a.bin?t=1");
    assert_eq!(back[1].url, "ftp://host/a@b.bin");
    assert_eq!(back[2].url, "https://host/p@th");
    assert_eq!(back[3].url, "magnet:?xt=urn:btih:abc@d");
}

#[test]
fn the_same_link_is_a_duplicate_of_the_list_or_of_an_earlier_line() {
    let mut known: HashSet<String> = HashSet::from(["https://a.example/x.bin".to_owned()]);
    let flags = duplicate_flags(
        &mut known,
        [
            "HTTPS://A.EXAMPLE:443/x.bin#frag",
            "https://a.example/new.bin",
            "https://a.example/new.bin",
        ]
        .into_iter(),
    );
    assert_eq!(flags, [true, false, true]);
}
