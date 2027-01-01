//! The downloads and their resume marks in the database file.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use tempfile::TempDir;
use xd_core::control::{
    Desired, Event, Failure, Page, Plan, Query, Snapshot, Sort, SortBy, State, Target,
};
use xd_core::resume::{Mark, SavedPiece, Validator};
use xd_core::source::{Purpose, Request};
use xd_runtime::store::SqliteDownloads;
use xd_store_kit::{Pool, open};
use xd_test_kit::store_suite::{DownloadStore, StoreError, store_suite};

fn id(number: u32) -> String {
    format!("dl_{number:026}")
}

fn download(number: u32, added_at: i64) -> Snapshot {
    Snapshot {
        id: id(number),
        name: format!("file{number}.bin"),
        target: Target::default(),
        request: Request {
            link: format!("https://host{number}.example/f.bin?token=1"),
            ..Request::default()
        },
        desired: Desired::Running,
        state: State::Queued,
        hold: None,
        paused_by: None,
        done: 0,
        size: Some(1000),
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Plan::default(),
        failure: None,
        added_at,
        revision: 1,
    }
}

fn mark() -> Mark {
    Mark {
        version: 1,
        validator: Some(Validator {
            value: "\"abc\"".into(),
            strong: true,
        }),
        size: Some(1000),
        modified: Some(5),
        pieces: vec![SavedPiece {
            start: 0,
            end: 500,
            done: 100,
        }],
    }
}

fn changed(snapshot: &Snapshot) -> Event {
    Event::Changed {
        id: snapshot.id.clone(),
        revision: snapshot.revision,
    }
}

async fn store_on(path: &Path) -> (Pool, SqliteDownloads) {
    let pool = open(path).await.expect("open");
    let store = SqliteDownloads::open(pool.clone()).await.expect("tables");
    (pool, store)
}

async fn fresh() -> (TempDir, Pool, SqliteDownloads) {
    let dir = TempDir::new().expect("temp dir");
    let (pool, store) = store_on(&dir.path().join("engine.db")).await;
    (dir, pool, store)
}

async fn run(pool: &Pool, sql: impl Into<String>) {
    let sql = sql.into();
    pool.write(move |tx| Ok(tx.execute_batch(&sql)?))
        .await
        .expect("sql");
}

async fn count(pool: &Pool, sql: &'static str) -> i64 {
    pool.read(move |c| Ok(c.query_row(sql, [], |r| r.get(0))?))
        .await
        .expect("count")
}

fn ids(page: &Page) -> Vec<String> {
    page.items.iter().map(|s| s.id.clone()).collect()
}

async fn listed(store: &SqliteDownloads, query: Query) -> Vec<String> {
    ids(&store.list(&query).await.expect("list"))
}

#[tokio::test]
async fn ac3_the_shared_suite_passes_on_a_file() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("engine.db");
    store_suite(async || {
        let (_, store) = store_on(&path).await;
        Arc::new(store) as Arc<dyn DownloadStore>
    })
    .await;
}

// AC1
#[tokio::test]
async fn ac1_accentless_search_finds_a_vietnamese_download_name() {
    let (_dir, _pool, store) = fresh().await;
    let mut item = download(1, 77);
    item.name = "Bài giảng Giải tích 1.mp4".into();
    store.save(&item, None, None).await.expect("save");
    let found = store
        .list(&Query {
            search: Some("bai giang".into()),
            ..Query::default()
        })
        .await
        .expect("search");
    assert_eq!(ids(&found), vec![id(1)]);
}

#[tokio::test]
async fn a_download_with_everything_set_comes_back_the_same() {
    let (_dir, _pool, store) = fresh().await;
    let mut full = download(1, 77);
    full.target = Target {
        root: "r".into(),
        folder: "a/b".into(),
        name: Some("n.bin".into()),
    };
    full.request.body = Some(Bytes::from_static(b"\x00form=1"));
    full.request.page = Some("https://page.example/".into());
    full.request.headers = vec![("Cookie".into(), "a=b".into())];
    full.request.credential = Some("site/x".into());
    full.request.purpose = Purpose::Page;
    full.request
        .options
        .insert("media".into(), serde_json::json!({"q": 1}));
    full.desired = Desired::Paused;
    full.state = State::Held;
    full.hold = Some(Failure::new("vpn.down").with("lane", "wan"));
    full.paused_by = Some(id(9));
    full.done = 12;
    full.size = None;
    full.group = Some("g".into());
    full.plan = Plan {
        connections: Some(4),
        bytes_per_sec: Some(5),
        queue: Some("night".into()),
        priority: -1,
    };
    full.failure = Some(Failure::new("disk.full").with("free", 3));
    full.revision = 7;
    store.save(&full, Some(&mark()), None).await.expect("save");
    let (back, kept) = store.load().await.expect("load").remove(0);
    assert_eq!(kept, Some(mark()));
    assert_eq!(store.mark(&full.id).await.expect("mark"), Some(mark()));
    assert_eq!(format!("{back:?}"), format!("{full:?}"));
    assert_eq!(back.request.body, full.request.body);
    assert_eq!(back.request.headers, full.request.headers);
    assert_eq!(back.request.credential, full.request.credential);
    assert_eq!(back.request.purpose, Purpose::Page);
    assert_eq!(back.request.options, full.request.options);
    assert_eq!(back.request.link, full.request.link);
    assert_eq!(back.request.method, "GET");
    assert_eq!(back.request.page, full.request.page);
    assert_eq!(back.plan, full.plan);
    assert_eq!(back.target, full.target);
    assert_eq!(back.hold, full.hold);
    assert_eq!(back.failure, full.failure);
    assert_eq!(
        (
            back.done,
            back.size,
            back.revision,
            back.state,
            back.desired
        ),
        (12, None, 7, State::Held, Desired::Paused)
    );
    assert_eq!(back.paused_by, full.paused_by);
    assert_eq!(back.group, full.group);
}

#[tokio::test]
async fn a_download_without_a_mark_has_none_and_saving_none_removes_the_mark() {
    let (_dir, pool, store) = fresh().await;
    let first = download(1, 1);
    store.save(&first, Some(&mark()), None).await.expect("save");
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM core_mark").await, 1);
    store.save(&first, None, None).await.expect("save");
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM core_mark").await, 0);
    assert_eq!(store.mark(&first.id).await.expect("mark"), None);
    assert_eq!(store.load().await.expect("load")[0].1, None);
    assert_eq!(store.events().await.expect("events"), []);
}

#[tokio::test]
async fn removing_takes_the_mark_along_and_writes_the_event_even_for_an_unknown_id() {
    let (_dir, pool, store) = fresh().await;
    let first = download(1, 1);
    store.save(&first, Some(&mark()), None).await.expect("save");
    let gone = Event::Removed { id: id(1) };
    store.remove(&id(1), &gone).await.expect("remove");
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM core_download").await, 0);
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM core_mark").await, 0);
    store.remove(&id(2), &gone).await.expect("unknown");
    assert_eq!(store.events().await.expect("events"), [gone.clone(), gone]);
}

#[tokio::test]
async fn ac1_an_error_after_the_first_statement_leaves_neither_state_nor_event() {
    let (_dir, pool, store) = fresh().await;
    let mut first = download(1, 1);
    store.save(&first, Some(&mark()), None).await.expect("save");
    run(
        &pool,
        "CREATE TRIGGER stop_event BEFORE INSERT ON kit_event \
         BEGIN SELECT RAISE(ABORT, 'stopped'); END",
    )
    .await;
    first.state = State::Completed;
    first.revision = 2;
    let event = Event::Completed {
        id: first.id.clone(),
    };
    let error = store
        .save(&first, None, Some(&event))
        .await
        .expect_err("stopped");
    assert!(matches!(&error, StoreError::Sql(text) if text.contains("stopped")));
    let rows = store.load().await.expect("load");
    assert_eq!((rows[0].0.state, rows[0].0.revision), (State::Queued, 1));
    assert_eq!(rows[0].1, Some(mark()));
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM kit_event").await, 0);
    let again = store.remove(&first.id, &event).await;
    assert!(again.is_err());
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM core_download").await, 1);
}

#[tokio::test]
async fn ac4_a_full_disk_stores_nothing_and_the_old_row_stays() {
    let (_dir, pool, store) = fresh().await;
    let mut first = download(1, 1);
    store.save(&first, None, None).await.expect("save");
    let pages = count(&pool, "PRAGMA page_count").await;
    run(&pool, format!("PRAGMA max_page_count = {pages}")).await;
    first.name = "x".repeat(200_000);
    first.revision = 2;
    let event = changed(&first);
    let error = store.save(&first, Some(&mark()), Some(&event)).await;
    assert_eq!(error, Err(StoreError::Full));
    let rows = store.load().await.expect("load");
    assert_eq!(
        (rows[0].0.name.as_str(), rows[0].0.revision),
        ("file1.bin", 1)
    );
    assert_eq!(rows[0].1, None);
    assert_eq!(store.events().await.expect("events"), []);
}

/// Adds `n` downloads in one transaction, `dl_` and 26 digits, one every second.
async fn many(pool: &Pool, n: u32) {
    run(
        pool,
        format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {n}) \
             INSERT INTO core_download SELECT 'dl_' || printf('%026d', i), 'local', 'user', NULL, \
             'file' || i, 'https://example.com', \
             '{{\"root\":\"\",\"folder\":\"\",\"name\":null}}', \
             '{{\"link\":\"https://example.com/f\",\"method\":\"GET\",\"page\":null,\
             \"headers\":[],\"body\":null,\"credential\":null,\"from_page\":false,\"options\":{{}}}}', \
             'running', 'queued', NULL, NULL, 0, 1000, NULL, 0, \
             '{{\"connections\":null,\"bytes_per_sec\":null,\"queue\":null,\"priority\":0}}', \
             NULL, 1, i * 1000, 'https://example.com/f', NULL FROM n"
        ),
    )
    .await;
}

#[tokio::test]
async fn ac2_the_first_page_of_ten_thousand_rows_stays_bounded() {
    let (_dir, pool, store) = fresh().await;
    many(&pool, 10_000).await;
    let page = store.list(&Query::default()).await.expect("list");
    assert_eq!(page.items.len(), 100);
    assert!(page.next.is_some());
}

#[tokio::test]
#[ignore = "wall-clock benchmark; run manually on a dedicated idle host"]
async fn benchmark_the_first_page_of_ten_thousand_under_fifty_milliseconds() {
    let (_dir, pool, store) = fresh().await;
    many(&pool, 10_000).await;
    let mut slowest = Duration::ZERO;
    for round in 0..100 {
        let started = Instant::now();
        let page = store.list(&Query::default()).await.expect("list");
        let took = started.elapsed();
        if round < 95 {
            slowest = slowest.max(took);
        }
        assert_eq!(page.items.len(), 100);
    }
    println!("slowest of the first 95: {slowest:?}");
    assert!(slowest < Duration::from_millis(50), "{slowest:?}");
}

#[tokio::test]
async fn pages_follow_next_newest_first_until_the_last_one() {
    let (_dir, pool, store) = fresh().await;
    many(&pool, 250).await;
    let mut seen = Vec::new();
    let mut query = Query::default();
    let mut sizes = Vec::new();
    loop {
        let page = store.list(&query).await.expect("list");
        sizes.push(page.items.len());
        seen.extend(ids(&page));
        match page.next {
            Some(next) => query.after = Some(next),
            None => break,
        }
    }
    let wanted: Vec<_> = (1..=250).rev().map(id).collect();
    assert_eq!((seen, sizes), (wanted, vec![100, 100, 50]));
}

#[tokio::test]
async fn a_page_that_ends_the_list_has_no_next_and_a_limit_is_kept_within_bounds() {
    let (_dir, pool, store) = fresh().await;
    many(&pool, 600).await;
    let big = Query {
        limit: 1000,
        ..Query::default()
    };
    let page = store.list(&big).await.expect("list");
    assert_eq!((page.items.len(), page.next.is_some()), (500, true));
    let rest = Query {
        skip: 500,
        ..Query::default()
    };
    let page = store.list(&rest).await.expect("list");
    assert_eq!((page.items.len(), page.next), (100, None));
    let one = Query {
        limit: 1,
        ..Query::default()
    };
    assert_eq!(listed(&store, one).await, [id(600)]);
    let skipped = Query {
        skip: 598,
        limit: 5,
        ..Query::default()
    };
    assert_eq!(listed(&store, skipped).await, [id(2), id(1)]);
}

#[tokio::test]
async fn every_order_is_followed_page_by_page_with_the_id_breaking_ties() {
    let (_dir, _pool, store) = fresh().await;
    let mut all = Vec::new();
    for (number, name, size, state) in [
        (1, "beta", Some(30), State::Running),
        (2, "Alpha", None, State::Held),
        (3, "gamma", Some(10), State::Queued),
        (4, "alpha", Some(30), State::Failed),
    ] {
        let mut one = download(number, i64::from(number) * 10);
        one.name = name.into();
        one.size = size;
        one.state = state;
        one.plan.priority = if number == 3 { 1 } else { 0 };
        all.push(one);
    }
    for one in &all {
        store.save(one, None, None).await.expect("save");
    }
    let order = |by, down| Sort { by, down };
    let wanted = [
        (order(SortBy::Added, true), [4, 3, 2, 1]),
        (order(SortBy::Added, false), [1, 2, 3, 4]),
        (order(SortBy::Name, false), [2, 4, 1, 3]),
        (order(SortBy::Name, true), [3, 1, 2, 4]),
        (order(SortBy::Size, true), [1, 4, 3, 2]),
        (order(SortBy::Size, false), [3, 1, 4, 2]),
        (order(SortBy::State, false), [2, 3, 1, 4]),
        (order(SortBy::State, true), [4, 1, 3, 2]),
        (order(SortBy::Place, true), [3, 1, 2, 4]),
    ];
    for (sort, expected) in wanted {
        let expected: Vec<_> = expected.map(id).to_vec();
        let mut query = Query {
            sort,
            limit: 1,
            ..Query::default()
        };
        let mut seen = Vec::new();
        loop {
            let page = store.list(&query).await.expect("list");
            seen.extend(ids(&page));
            match page.next {
                Some(next) => query.after = Some(next),
                None => break,
            }
        }
        assert_eq!(seen, expected, "{:?} {}", sort.by, sort.down);
    }
}

#[tokio::test]
async fn the_filters_of_a_query_narrow_the_list() {
    let (_dir, _pool, store) = fresh().await;
    let mut a = download(1, 1);
    a.owner = "ann".into();
    a.plan.queue = Some("night".into());
    a.group = Some("g1".into());
    a.name = "Linux_100%.iso".into();
    let mut b = download(2, 2);
    b.state = State::Paused;
    b.request.link = "https://Mirror.Example/x".into();
    let mut c = download(3, 3);
    c.state = State::Failed;
    for one in [&a, &b, &c] {
        store.save(one, None, None).await.expect("save");
    }
    let by = |query: Query| listed(&store, query);
    let owner = Query {
        owner: Some("ann".into()),
        ..Query::default()
    };
    assert_eq!(by(owner).await, [id(1)]);
    let queue = Query {
        queue: Some("night".into()),
        ..Query::default()
    };
    assert_eq!(by(queue).await, [id(1)]);
    let group = Query {
        group: Some("g1".into()),
        ..Query::default()
    };
    assert_eq!(by(group).await, [id(1)]);
    let states = Query {
        states: vec![State::Paused, State::Failed],
        ..Query::default()
    };
    assert_eq!(by(states).await, [id(3), id(2)]);
    let search = |text: &str| Query {
        search: Some(text.into()),
        ..Query::default()
    };
    assert_eq!(by(search("LINUX_100%")).await, [id(1)]);
    assert_eq!(by(search("mirror.example")).await, [id(2)]);
    assert_eq!(by(search("100\\")).await, Vec::<String>::new());
    assert_eq!(by(search("x_x")).await, Vec::<String>::new());
    let unknown = Query {
        filter: vec![("tag".into(), "Linux".into())],
        ..Query::default()
    };
    assert_eq!(by(unknown).await, Vec::<String>::new());
}

#[tokio::test]
async fn a_next_that_is_not_ours_is_refused() {
    let (_dir, _pool, store) = fresh().await;
    for after in ["!!!", "bm90IGpzb24"] {
        let query = Query {
            after: Some(after.into()),
            ..Query::default()
        };
        let error = store.list(&query).await.expect_err("refused");
        assert!(matches!(error, StoreError::Damaged(_)), "{error:?}");
    }
}

#[tokio::test]
async fn a_row_that_cannot_be_understood_is_damaged_not_skipped() {
    let damage = [
        "UPDATE core_download SET state = 'flying'",
        "UPDATE core_download SET desired = 'flying'",
        "UPDATE core_download SET target_json = '{'",
        "UPDATE core_download SET plan_json = '{'",
        "UPDATE core_download SET request_json = '{'",
        "UPDATE core_download SET hold = '{'",
        "UPDATE core_download SET failure_json = '{'",
        "UPDATE core_download SET request_json = \
         REPLACE(request_json, '\"body\":null', '\"body\":\"***\"')",
        "UPDATE core_mark SET json = '{'",
    ];
    for sql in damage {
        let (_dir, pool, store) = fresh().await;
        store
            .save(&download(1, 1), Some(&mark()), None)
            .await
            .expect("save");
        run(&pool, sql).await;
        let error = store.load().await.expect_err(sql);
        assert!(matches!(error, StoreError::Damaged(_)), "{sql}: {error:?}");
        let error = store.list(&Query::default()).await;
        assert_eq!(error.is_err(), !sql.contains("core_mark"), "{sql}");
        assert!(store.mark(&id(1)).await.is_err() == sql.contains("core_mark"));
    }
}

#[tokio::test]
async fn opening_twice_keeps_the_data_and_the_tables_belong_to_the_core() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("engine.db");
    let (_, first) = store_on(&path).await;
    first.save(&download(1, 1), None, None).await.expect("save");
    let (pool, second) = store_on(&path).await;
    assert_eq!(second.load().await.expect("load").len(), 1);
    let foreign = "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' \
                   AND name NOT LIKE 'core\\_%' ESCAPE '\\' AND name NOT LIKE 'kit\\_%' ESCAPE '\\' \
                   AND name NOT LIKE 'library\\_%' ESCAPE '\\' \
                   AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'";
    assert_eq!(count(&pool, foreign).await, 0);
    assert_eq!(
        count(
            &pool,
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'library_search'"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn normal_link_is_stored_indexed_and_backfilled_ac3() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("engine.db");
    let (pool, store) = store_on(&path).await;

    let mut older = download(1, 10);
    older.request.link = "http://A.example:80/x#first".into();
    let mut newer = download(2, 20);
    newer.request.link = "HTTP://a.example/x".into();
    store.save(&older, None, None).await.expect("save older");
    store.save(&newer, None, None).await.expect("save newer");

    assert_eq!(
        store.duplicate_of("http://a.example/x").await.unwrap(),
        Some(id(2))
    );
    assert_eq!(store.duplicate_of("").await.unwrap(), None);
    assert_eq!(
        store.duplicate_of("http://other.example/x").await.unwrap(),
        None
    );

    let plan: String = pool
        .read(|c| {
            Ok(c.query_row(
                "EXPLAIN QUERY PLAN SELECT id FROM core_download WHERE normal_link = ?1 \
                 ORDER BY added_at DESC, id DESC LIMIT 1",
                ["http://a.example/x"],
                |r| r.get::<_, String>(3),
            )?)
        })
        .await
        .expect("plan");
    assert!(
        plan.contains("core_download_normal_link"),
        "expected index usage, got: {plan}"
    );

    // Clearing normal_link simulates rows written before migration v4; reopen backfills them.
    run(&pool, "UPDATE core_download SET normal_link = ''").await;
    drop(store);
    drop(pool);
    let (_, reopened) = store_on(&path).await;
    assert_eq!(
        reopened.duplicate_of("http://a.example/x").await.unwrap(),
        Some(id(2))
    );
}

#[tokio::test]
async fn ac1_the_missing_filter_finds_the_gone_files_and_leaves_disk_away_alone() {
    let (_dir, pool, store) = fresh().await;
    xd_feature_library::prepare(&pool)
        .await
        .expect("library tables");
    for number in 1..=4 {
        store
            .save(&download(number, 10), None, None)
            .await
            .expect("save");
    }
    run(
        &pool,
        format!(
            "INSERT INTO library_presence VALUES ('{}', 'gone', 1), ('{}', 'disk_away', 1), ('{}', 'here', 1)",
            id(1),
            id(2),
            id(3)
        ),
    )
    .await;
    let asked = |value: &str| Query {
        filter: vec![("missing".into(), value.into())],
        ..Query::default()
    };
    assert_eq!(listed(&store, asked("true")).await, vec![id(1)]);
    let mut rest = listed(&store, asked("false")).await;
    rest.sort();
    assert_eq!(rest, vec![id(2), id(3), id(4)]);
    assert!(listed(&store, asked("maybe")).await.is_empty());
}

#[tokio::test]
async fn finished_at_and_finished_times_read_only_recorded_completion_times() {
    let (_dir, pool, store) = fresh().await;
    store.save(&download(1, 10), None, None).await.unwrap();
    store.save(&download(2, 20), None, None).await.unwrap();
    run(
        &pool,
        format!(
            "UPDATE core_download SET finished_at = 1700000000000 WHERE id = '{}'",
            id(1)
        ),
    )
    .await;

    assert_eq!(
        xd_runtime::store::finished_at(&pool, &id(1)).await.unwrap(),
        Some(1_700_000_000_000)
    );
    assert_eq!(
        xd_runtime::store::finished_at(&pool, &id(2)).await.unwrap(),
        None
    );
    assert_eq!(
        xd_runtime::store::finished_at(&pool, &id(99))
            .await
            .unwrap(),
        None
    );

    assert!(store.finished_times(&[]).await.unwrap().is_empty());
    let found = store.finished_times(&[id(1), id(2), id(99)]).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found.get(&id(1)), Some(&1_700_000_000_000));
}
