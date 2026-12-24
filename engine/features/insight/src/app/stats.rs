//! Statistics by day, site and lane: counts every finished download once and adds them up.
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Days, NaiveDate};
use chrono_tz::Tz;
use xd_core::control::{Event, Stop};
use xd_store_kit::{Pool, StoreError, StoredEvent};

use crate::domain::gain::{LaneShare, gain, seconds};
use crate::store::daily::{Add, Period, Sums, add_once, period};

/// The name under which the feature follows the stored events.
const LISTENER: &str = "insight.stats";
/// The days that are shown when the request does not say.
pub const DEFAULT_DAYS: i64 = 30;
/// The most days that may be asked for.
pub const MOST_DAYS: i64 = 366;

/// What the engine knows about a finished download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finished {
    /// The site (host) the file came from.
    pub site: String,
    /// What every lane loaded and for how long.
    pub shares: Vec<LaneShare>,
    /// The name of the main lane.
    pub main: String,
    /// The time of the whole download.
    pub total: Duration,
}

/// Where the figures come from: the measurements of the workers (XDWL-480), the time zone of the
/// module schedule and the clock.
#[async_trait]
pub trait Facts: Send + Sync {
    /// The measurements of a finished download, or `None` when they are not known.
    async fn finished(&self, id: &str) -> Option<Finished>;
    /// The time zone of the module schedule.
    async fn zone(&self) -> Tz;
    /// Now, as Unix time in milliseconds.
    fn now(&self) -> i64;
}

/// The figures of a period.
#[derive(Debug, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct Stats {
    /// First day, `YYYY-MM-DD`.
    pub from: String,
    /// Last day, `YYYY-MM-DD`.
    pub to: String,
    /// All bytes.
    pub total_bytes: i64,
    /// All files.
    pub files: i64,
    /// Bytes per second of the time in which lanes loaded.
    pub average_bytes_per_sec: i64,
    /// Tries that failed.
    pub retries: i64,
    /// Seconds that second lanes saved.
    pub saved_seconds: i64,
    /// Bytes of every day of the period, also the days with nothing.
    pub days: Vec<DayBytes>,
    /// The ten largest sites.
    pub sites: Vec<SiteBytes>,
    /// Every lane.
    pub lanes: Vec<LaneBytes>,
}

/// Bytes of one day.
#[derive(Debug, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct DayBytes {
    /// The day, `YYYY-MM-DD`.
    pub day: String,
    /// Bytes.
    pub bytes: i64,
}

/// Bytes of one site.
#[derive(Debug, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct SiteBytes {
    /// The site.
    pub key: String,
    /// Bytes.
    pub bytes: i64,
}

/// Bytes of one lane.
#[derive(Debug, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct LaneBytes {
    /// The lane.
    pub key: String,
    /// Bytes.
    pub bytes: i64,
    /// How much faster the download was with the other lanes, weighted by bytes; `null` for a lane
    /// that was always the main lane.
    pub faster_percent: Option<i64>,
}

/// The day of a moment in a time zone. `at` is Unix time in milliseconds.
#[must_use]
pub fn day_of(at: i64, zone: Tz) -> NaiveDate {
    DateTime::from_timestamp_millis(at)
        .unwrap_or(DateTime::UNIX_EPOCH)
        .with_timezone(&zone)
        .date_naive()
}

fn percent_faster(gain: &crate::domain::gain::Gain) -> u64 {
    let main = u128::from(gain.main_bytes_per_sec.max(1));
    let more = u128::from(gain.all_bytes_per_sec).saturating_sub(main);
    u64::try_from(more * 100 / main).unwrap_or(u64::MAX)
}

fn lane_add(day: &str, finished: &Finished, lane: &str, percent: Option<u64>) -> Add {
    let own = finished.shares.iter().filter(|s| s.lane == lane);
    let (bytes, active) = own.fold((0_u64, Duration::ZERO), |(b, a), s| {
        (b.saturating_add(s.bytes), a + s.active)
    });
    let counts = lane != finished.main;
    let weighted = percent.filter(|_| counts);
    Add {
        day: day.to_owned(),
        site: finished.site.clone(),
        lane: lane.to_owned(),
        bytes,
        files: 0,
        saved_seconds: 0,
        running_seconds: seconds(active),
        faster_weighted: weighted.map_or(0, |p| p.saturating_mul(bytes)),
        faster_bytes: weighted.map_or(0, |_| bytes),
    }
}

/// One row for every lane that loaded, and for the main lane always: it carries the file, the
/// retries and the seconds that were saved.
fn adds(day: &str, finished: &Finished) -> Vec<Add> {
    let measured = gain(&finished.shares, &finished.main, finished.total);
    let percent = measured.as_ref().map(percent_faster);
    let mut lanes: Vec<&str> = vec![finished.main.as_str()];
    for share in &finished.shares {
        if !lanes.contains(&share.lane.as_str()) {
            lanes.push(share.lane.as_str());
        }
    }
    let mut rows: Vec<Add> = lanes
        .into_iter()
        .map(|lane| lane_add(day, finished, lane, percent))
        .collect();
    rows[0].files = 1;
    rows[0].saved_seconds = measured.map_or(0, |g| seconds(g.saved));
    rows
}

/// Counts one stored event: a finished download is added to its day, site and lanes. Another kind
/// of event, a download that is not known and an event number that was seen are skipped.
///
/// # Errors
/// The error of the store.
pub async fn count(pool: &Pool, facts: &dyn Facts, stored: &StoredEvent) -> Result<(), StoreError> {
    let Event::Completed { id } = &stored.event else {
        return Ok(());
    };
    let Some(finished) = facts.finished(id).await else {
        return Ok(());
    };
    let day = day_of(stored.at, facts.zone().await).to_string();
    add_once(pool, stored.id, id, adds(&day, &finished)).await?;
    Ok(())
}

/// Follows the stored events until `stop` and counts every finished download.
pub async fn listen(pool: Pool, facts: Arc<dyn Facts>, stop: Stop) {
    let own = pool.clone();
    let handle = async move |stored: StoredEvent| count(&own, &*facts, &stored).await;
    xd_store_kit::listen(pool, LISTENER, handle, stop).await;
}

fn faster_percent(sums: &Sums) -> Option<i64> {
    (sums.faster_bytes > 0).then(|| sums.faster_weighted / sums.faster_bytes)
}

fn every_day(from: NaiveDate, to: NaiveDate, known: &[(String, i64)]) -> Vec<DayBytes> {
    from.iter_days()
        .take_while(|day| *day <= to)
        .map(|day| {
            let key = day.to_string();
            let bytes = known.iter().find(|(d, _)| *d == key).map_or(0, |(_, b)| *b);
            DayBytes { day: key, bytes }
        })
        .collect()
}

fn shown(from: NaiveDate, to: NaiveDate, period: Period) -> Stats {
    let total = &period.total;
    let average = total.bytes.checked_div(total.running_seconds).unwrap_or(0);
    Stats {
        from: from.to_string(),
        to: to.to_string(),
        total_bytes: total.bytes,
        files: total.files,
        average_bytes_per_sec: average,
        retries: total.retries,
        saved_seconds: total.saved_seconds,
        days: every_day(from, to, &period.days),
        sites: period
            .sites
            .into_iter()
            .map(|(key, bytes)| SiteBytes { key, bytes })
            .collect(),
        lanes: period
            .lanes
            .iter()
            .map(|(key, sums)| LaneBytes {
                key: key.clone(),
                bytes: sums.bytes,
                faster_percent: faster_percent(sums),
            })
            .collect(),
    }
}

/// The figures of the last `days` days (1 to [`MOST_DAYS`]) up to today in the time zone of the
/// schedule.
///
/// # Errors
/// The error of the store.
pub async fn report(pool: &Pool, facts: &dyn Facts, days: i64) -> Result<Stats, StoreError> {
    let to = day_of(facts.now(), facts.zone().await);
    let back = Days::new(u64::try_from(days.clamp(1, MOST_DAYS) - 1).unwrap_or(0));
    let from = to.checked_sub_days(back).unwrap_or(NaiveDate::MIN);
    let found = period(pool, &from.to_string(), &to.to_string()).await?;
    Ok(shown(from, to, found))
}
