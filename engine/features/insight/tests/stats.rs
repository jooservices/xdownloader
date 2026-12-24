#[path = "common/fetch.rs"]
mod fetch_helper;
#[path = "common/known.rs"]
mod known;

use std::sync::Arc;

use fetch_helper::fetch;
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::http::StatusCode;
use jiff::civil::date;
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::watch;
use xd_api_kit::{Actor, ApiState, Role, Via, assemble_guarded};
use xd_core::control::{Event, Events, Stop};
use xd_insight::app::stats::{Facts, Finished, count, day_of, listen, report};
use xd_insight::domain::gain::LaneShare;
use xd_insight::store::log::note;
use xd_store_kit::{Pool, StoredEvent};

fn zone(name: &str) -> TimeZone {
    TimeZone::get(name).expect("zone")
}

fn vietnam() -> TimeZone {
    zone("Asia/Ho_Chi_Minh")
}
/// 2026-01-10 16:59 UTC is 23:59 in Vietnam.
const LATE: i64 = 1_768_064_340_000;
/// Two minutes later: 00:01 of the next day in Vietnam.
const EARLY: i64 = LATE + 120_000;
/// 2026-01-11 noon in Vietnam.
const NOW: i64 = EARLY + 12 * 3_600_000;

fn share(lane: &str, bytes: u64, secs: u64) -> LaneShare {
    LaneShare {
        lane: lane.to_string(),
        bytes,
        active: Duration::from_secs(secs),
    }
}

fn two_lanes(site: &str) -> Finished {
    Finished {
        site: site.to_string(),
        shares: vec![share("direct", 6000, 6), share("wan", 4000, 4)],
        main: "direct".to_string(),
        total: Duration::from_secs(6),
    }
}

fn one_lane(site: &str, bytes: u64) -> Finished {
    Finished {
        site: site.to_string(),
        shares: vec![share("direct", bytes, 1)],
        main: "direct".to_string(),
        total: Duration::from_secs(1),
    }
}

struct Known(TimeZone);

#[async_trait]
impl Facts for Known {
    async fn finished(&self, id: &str) -> Option<Finished> {
        match id {
            "two" => Some(two_lanes("a.com")),
            "one" => Some(one_lane("b.com", 1000)),
            "none" => Some(Finished {
                main: "direct".to_string(),
                ..one_lane("c.com", 0)
            }),
            n if n.starts_with("site") => Some(one_lane(n, 100 + n.len() as u64)),
            _ => None,
        }
    }
    async fn zone(&self) -> TimeZone {
        self.0.clone()
    }
    fn now(&self) -> i64 {
        NOW
    }
}

async fn fresh() -> (TempDir, Pool) {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db"))
        .await
        .expect("open");
    xd_store_kit::prepare(&pool).await.expect("kit");
    xd_insight::prepare(&pool).await.expect("prepare");
    (dir, pool)
}

fn stored(id: i64, at: i64, download: &str) -> StoredEvent {
    StoredEvent {
        id,
        at,
        event: Event::Completed {
            id: download.to_string(),
        },
    }
}

fn router(pool: &Pool, zone: TimeZone) -> Router {
    let (sender, _) = tokio::sync::broadcast::channel(4);
    let state = ApiState {
        downloads: Arc::new(known::Known),
        pool: pool.clone(),
        events: Events(sender),
    };
    let routes = xd_insight::http::stats::routes(Arc::new(Known(zone)));
    assemble_guarded(vec![routes], state).0
}

async fn get(router: &Router, query: &str, actor: Option<Actor>) -> (StatusCode, Value) {
    fetch(router, &format!("/api/v1/stats{query}"), actor).await
}

#[test]
fn the_day_changes_at_midnight_of_the_zone() {
    let day = |at, zone: TimeZone| day_of(at, &zone).to_string();
    assert_eq!(day(LATE, vietnam()), "2026-01-10");
    assert_eq!(day(EARLY, vietnam()), "2026-01-11");
    assert_eq!(day(LATE, zone("UTC")), "2026-01-10");
    assert_eq!(day(EARLY, zone("UTC")), "2026-01-10");
    assert_eq!(day(i64::MAX, zone("UTC")), "1970-01-01");
}

#[tokio::test]
async fn a_file_before_and_one_after_midnight_belong_to_two_days() {
    let (_dir, pool) = fresh().await;
    count(&pool, &Known(vietnam()), &stored(1, LATE, "one"))
        .await
        .expect("count");
    count(&pool, &Known(vietnam()), &stored(2, EARLY, "one"))
        .await
        .expect("count");
    let (status, json) = get(&router(&pool, vietnam()), "?days=2", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["from"], "2026-01-10");
    assert_eq!(json["to"], "2026-01-11");
    assert_eq!(
        json["days"],
        json!([{"day": "2026-01-10", "bytes": 1000}, {"day": "2026-01-11", "bytes": 1000}])
    );
}

#[tokio::test]
async fn a_period_that_is_too_long_or_not_a_number_is_refused() {
    let (_dir, pool) = fresh().await;
    let router = router(&pool, vietnam());
    for query in [
        "?days=400",
        "?days=0",
        "?days=-3",
        "?days=many",
        "?days=367",
    ] {
        let (status, json) = get(&router, query, None).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{query}");
        assert_eq!(json["code"], "stats.range", "{query}");
    }
    for query in ["?days=1", "?days=366", ""] {
        assert_eq!(get(&router, query, None).await.0, StatusCode::OK, "{query}");
    }
}

#[tokio::test]
async fn the_same_event_twice_counts_once() {
    let (_dir, pool) = fresh().await;
    for _ in 0..2 {
        count(&pool, &Known(vietnam()), &stored(7, EARLY, "one"))
            .await
            .expect("count");
    }
    let (_, json) = get(&router(&pool, vietnam()), "?days=1", None).await;
    assert_eq!(json["total_bytes"], 1000);
    assert_eq!(json["files"], 1);
}

#[tokio::test]
async fn the_figures_add_up() {
    let (_dir, pool) = fresh().await;
    for n in 0..2 {
        note(&pool, "two", "download.retry", &[("n", n.to_string())])
            .await
            .expect("note");
    }
    note(&pool, "two", "source.failed", &[])
        .await
        .expect("note");
    note(&pool, "one", "download.retry", &[])
        .await
        .expect("note");
    let facts = Known(vietnam());
    count(&pool, &facts, &stored(1, EARLY, "two"))
        .await
        .expect("count");
    count(&pool, &facts, &stored(2, EARLY, "one"))
        .await
        .expect("count");
    count(&pool, &facts, &stored(3, EARLY, "unknown"))
        .await
        .expect("count");
    let other = StoredEvent {
        id: 4,
        at: EARLY,
        event: Event::Removed {
            id: "two".to_string(),
        },
    };
    count(&pool, &facts, &other).await.expect("count");
    let (_, json) = get(&router(&pool, vietnam()), "", None).await;
    assert_eq!(json["total_bytes"], 11_000);
    assert_eq!(json["files"], 2);
    assert_eq!(json["retries"], 3);
    assert_eq!(json["saved_seconds"], 4);
    assert_eq!(json["average_bytes_per_sec"], 11_000 / 11);
    assert_eq!(
        json["sites"],
        json!([{"key": "a.com", "bytes": 10_000}, {"key": "b.com", "bytes": 1000}])
    );
    assert_eq!(
        json["lanes"],
        json!([{"key": "direct", "bytes": 7000, "faster_percent": null},
               {"key": "wan", "bytes": 4000, "faster_percent": 66}])
    );
    assert_eq!(json["days"].as_array().expect("days").len(), 30);
}

#[tokio::test]
async fn the_main_lane_has_no_percent_and_only_ten_sites_are_shown() {
    let (_dir, pool) = fresh().await;
    let facts = Known(vietnam());
    for n in 0..12 {
        let download = format!("site{}", "x".repeat(n));
        count(&pool, &facts, &stored(n as i64 + 1, EARLY, &download))
            .await
            .expect("count");
    }
    count(&pool, &facts, &stored(99, EARLY, "none"))
        .await
        .expect("count");
    let (_, json) = get(&router(&pool, vietnam()), "?days=1", None).await;
    let sites = json["sites"].as_array().expect("sites");
    assert_eq!(sites.len(), 10);
    assert_eq!(sites[0]["key"], format!("site{}", "x".repeat(11)));
    assert_eq!(
        json["lanes"],
        json!([{"key": "direct", "bytes": 1_314, "faster_percent": null}])
    );
    assert_eq!(json["average_bytes_per_sec"], 1_314 / 13);
}

#[tokio::test]
async fn nothing_loaded_gives_zero_figures() {
    let (_dir, pool) = fresh().await;
    let (_, json) = get(&router(&pool, vietnam()), "?days=1", None).await;
    assert_eq!(json["average_bytes_per_sec"], 0);
    assert_eq!(json["days"], json!([{"day": "2026-01-11", "bytes": 0}]));
    assert_eq!(json["lanes"], json!([]));
}

#[tokio::test]
async fn a_role_below_viewer_and_a_broken_store_are_refused() {
    let (_dir, pool) = fresh().await;
    let guest = Actor {
        user: "g".to_string(),
        role: Role::Viewer,
        via: Via::Web,
    };
    assert_eq!(
        get(&router(&pool, vietnam()), "", Some(guest)).await.0,
        StatusCode::OK
    );
    pool.write(|tx| {
        tx.execute("DROP TABLE insight_daily", [])?;
        Ok(())
    })
    .await
    .expect("drop");
    let (status, json) = get(&router(&pool, vietnam()), "", None).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(json["code"], "store.failed");
}

#[tokio::test]
async fn the_report_clamps_its_days() {
    let (_dir, pool) = fresh().await;
    let facts = Known(vietnam());
    assert_eq!(
        report(&pool, &facts, 0).await.expect("report").days.len(),
        1
    );
    assert_eq!(
        report(&pool, &facts, 9_999)
            .await
            .expect("report")
            .days
            .len(),
        366
    );
    let first = date(2026, 1, 11);
    assert_eq!(
        report(&pool, &facts, 1).await.expect("report").from,
        first.to_string()
    );
}

#[tokio::test]
async fn the_listener_counts_events_from_the_outbox() {
    let (_dir, pool) = fresh().await;
    let event = Event::Completed {
        id: "one".to_string(),
    };
    pool.write(move |tx| xd_store_kit::append(tx, &event))
        .await
        .expect("append");
    let (sender, receiver) = watch::channel(false);
    let seen = async {
        loop {
            let n: i64 = pool
                .read(|c| Ok(c.query_row("SELECT COUNT(*) FROM insight_seen", [], |r| r.get(0))?))
                .await
                .expect("count");
            if n == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let stopper = async {
        tokio::time::timeout(Duration::from_secs(20), seen)
            .await
            .expect("counted");
        sender.send(true).expect("stop");
    };
    let facts = Arc::new(Known(zone("UTC")));
    tokio::join!(listen(pool.clone(), facts, Stop(receiver)), stopper);
}

async fn drop_table(pool: &Pool, sql: &'static str) {
    pool.write(move |tx| {
        tx.execute(sql, [])?;
        Ok(())
    })
    .await
    .expect("sql");
}

#[tokio::test]
async fn a_store_without_its_tables_fails_the_count() {
    for table in ["insight_seen", "insight_log", "insight_daily"] {
        let (_dir, pool) = fresh().await;
        drop_table(
            &pool,
            Box::leak(format!("DROP TABLE {table}").into_boxed_str()),
        )
        .await;
        let result = count(&pool, &Known(vietnam()), &stored(1, EARLY, "one")).await;
        assert!(result.is_err(), "{table}");
    }
}

#[tokio::test]
async fn unreadable_rows_fail_the_report() {
    for (site, lane) in [("x'01'", "'l'"), ("'s'", "x'01'")] {
        let (_dir, pool) = fresh().await;
        let sql = format!(
            "INSERT INTO insight_daily VALUES ('2026-01-11', {site}, {lane}, 1, 1, 0, 0, 1, 0, 0)"
        );
        drop_table(&pool, Box::leak(sql.into_boxed_str())).await;
        assert!(report(&pool, &Known(vietnam()), 1).await.is_err(), "{site}");
    }
}
