use xd_net_kit::{ListedEntry, PAGE, page, parse_list, parse_mlsd};

fn entry(name: &str) -> ListedEntry {
    ListedEntry {
        name: name.to_owned(),
        path: format!("/pub/{name}"),
        folder: false,
        size: None,
        modified: None,
    }
}

fn many(count: usize) -> Vec<ListedEntry> {
    (0..count).map(|n| entry(&format!("file{n:05}"))).collect()
}

/// XDWL-354 AC1 promises the first page "within a second"; a busy machine cannot prove it.
#[test]
#[ignore = "wall-clock benchmark; run manually on a dedicated idle host"]
fn benchmark_the_first_page_of_ten_thousand_comes_within_a_second() {
    let all = many(10_000);
    let started = std::time::Instant::now();
    let (items, _) = page(all, None);
    let took = started.elapsed();
    println!("the first page came in {took:?}");
    assert_eq!(items.len(), PAGE);
    assert!(took < std::time::Duration::from_secs(1), "{took:?}");
}

#[test]
fn the_first_page_of_ten_thousand_has_200_entries_and_a_cursor() {
    let (items, next) = page(many(10_000), None);
    assert_eq!(items.len(), PAGE);
    assert_eq!(PAGE, 200);
    assert_eq!(items[0].name, "file00000");
    assert_eq!(next.as_deref(), Some("/pub/file00199"));
}

#[test]
fn the_pages_follow_each_other_without_gap_or_repeat() {
    let mut seen = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let (items, next) = page(many(450), after.as_deref());
        seen.extend(items.into_iter().map(|e| e.name));
        match next {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }
    assert_eq!(seen.len(), 450);
    assert!(seen.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn the_last_page_has_no_cursor_and_a_full_last_page_neither() {
    let (items, next) = page(many(PAGE), None);
    assert_eq!((items.len(), next), (PAGE, None));
    let (items, next) = page(many(5), None);
    assert_eq!((items.len(), next), (5, None));
}

#[test]
fn a_cursor_beyond_the_end_gives_an_empty_page() {
    let (items, next) = page(many(3), Some("/pub/zzz"));
    assert!(items.is_empty());
    assert_eq!(next, None);
}

#[test]
fn the_entries_are_sorted_before_they_are_cut() {
    let (items, _) = page(vec![entry("b"), entry("a"), entry("c")], Some("/pub/a"));
    let names: Vec<_> = items.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["b", "c"]);
}

#[test]
fn mlsd_gives_kind_size_and_date() {
    let text = "type=cdir;modify=20240101000000; .\r\n\
                type=pdir;modify=20240101000000; ..\r\n\
                type=dir;modify=20240102030405; sub folder\r\n\
                type=file;size=1234;modify=20240102030405.250; a b.txt\r\n\
                type=OS.unix=slink:/x;size=3; link\r\n\
                size=5;perm=r; plain\n\
                nofacts\n\
                type=file;size=x;modify=2024; odd\n\
                type=file;size=1;modify=20241301000000; badmonth\n\
                type=file;size=1;modify=2024010a000000; baddigit\n\
                type=file;modify=20240615120000; june\n\
                \n";
    let got = parse_mlsd(text, "/pub/");
    let got: Vec<Row> = got.iter().map(row).collect();
    let june = Some(1_718_452_800_000);
    let moment = Some(1_704_164_645_000);
    let want = [
        ("/pub/sub folder", true, None, moment),
        ("/pub/a b.txt", false, Some(1234), moment),
        ("/pub/link", false, Some(3), None),
        ("/pub/plain", false, Some(5), None),
        ("/pub/odd", false, None, None),
        ("/pub/badmonth", false, Some(1), None),
        ("/pub/baddigit", false, Some(1), None),
        ("/pub/june", false, None, june),
    ];
    assert_eq!(got, want);
}

type Row<'a> = (&'a str, bool, Option<u64>, Option<i64>);

fn row(entry: &ListedEntry) -> Row<'_> {
    (&entry.path, entry.folder, entry.size, entry.modified)
}

#[test]
fn mlsd_in_the_root_folder_has_one_slash() {
    assert_eq!(parse_mlsd("type=file; x\n", "/")[0].path, "/x");
    assert_eq!(parse_mlsd("type=file; x\n", "")[0].path, "/x");
}

#[test]
fn list_gives_kind_size_and_name() {
    let text = "total 12\r\n\
                drwxr-xr-x   2 ftp ftp     4096 Jan  2 12:34 docs\r\n\
                -rw-r--r--   1 ftp ftp     1234 Jan  2  2023 my file.txt\r\n\
                lrwxrwxrwx   1 ftp ftp        4 Jan  2 12:34 shortcut -> docs\r\n\
                drwxr-xr-x   2 ftp ftp     4096 Jan  2 12:34 .\r\n\
                drwxr-xr-x   2 ftp ftp     4096 Jan  2 12:34 ..\r\n\
                -rw-r--r--   1 ftp ftp      abc Jan  2 12:34 nosize\r\n\
                too short\r\n\
                -rw-r--r--   1 ftp ftp     1234 Jan  2 12:34 \r\n\
                \r\n";
    let got = parse_list(text, "/pub");
    let got: Vec<Row> = got.iter().map(row).collect();
    let want = [
        ("/pub/docs", true, Some(4096), None),
        ("/pub/my file.txt", false, Some(1234), None),
        ("/pub/shortcut", false, Some(4), None),
        ("/pub/nosize", false, None, None),
    ];
    assert_eq!(got, want);
}
