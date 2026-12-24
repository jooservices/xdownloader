//! The daily copy of the download list: at 03:00 of the computer, or at the next start when the
//! engine was off at that time.
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::sleep;
use xd_core::control::Stop;
use xd_store_kit::Pool;

use crate::Log;
use crate::http::KEEP;

const SECOND: i64 = 1000;
const HOUR: i64 = 3_600 * SECOND;
const DAY: i64 = 24 * HOUR;
/// The copy is made at 03:00.
const AT: i64 = 3 * HOUR;
/// The wait ends a second late, so that a clock that is a little early does not make two copies.
const LATE: i64 = SECOND;

/// A moment on the clock of the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Moment {
    /// Milliseconds since 1970 in UTC.
    pub now: i64,
    /// Seconds that the local time is ahead of UTC.
    pub offset: i64,
}

impl Moment {
    /// The latest 03:00 of the computer that is not after this moment, in UTC.
    fn last_due(self) -> i64 {
        let local = self.now + self.offset * SECOND;
        let today = local.div_euclid(DAY) * DAY + AT;
        let due = if today <= local { today } else { today - DAY };
        due - self.offset * SECOND
    }

    /// How long until the next 03:00.
    fn wait(self) -> Duration {
        let ms = self.last_due() + DAY - self.now + LATE;
        Duration::from_millis(ms.unsigned_abs())
    }

    /// Was the last 03:00 passed without an automatic copy after it?
    fn missed(self, last: Option<i64>) -> bool {
        last.is_none_or(|made| made < self.last_due())
    }
}

/// The clock of the computer.
pub(crate) fn system_clock() -> Moment {
    let now = chrono::Utc::now().timestamp_millis();
    let offset = chrono::Local::now().offset().local_minus_utc();
    Moment {
        now,
        offset: i64::from(offset),
    }
}

/// What makes the copies.
pub(crate) struct Daily {
    pub pool: Pool,
    pub folder: PathBuf,
    pub log: Arc<Log>,
    pub clock: Arc<dyn Fn() -> Moment + Send + Sync>,
}

impl Daily {
    fn last_automatic(&self) -> Option<i64> {
        let all = xd_store_kit::list(&self.folder).ok()?;
        all.iter()
            .find(|saved| saved.automatic)
            .map(|saved| saved.created_at)
    }

    async fn once(&self) {
        let made = xd_store_kit::copy(&self.pool, &self.folder, KEEP, true).await;
        if let Err(error) = made {
            self.log
                .write("warn", "backup failed", &[("code", error.code())]);
        }
    }

    /// Makes the missed copy, then one every day, until `stop`.
    pub(crate) async fn run(self, mut stop: Stop) {
        if (self.clock)().missed(self.last_automatic()) {
            self.once().await;
        }
        loop {
            let wait = (self.clock)().wait();
            tokio::select! {
                () = stop.wait() => return,
                () = sleep(wait) => self.once().await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-24T10:00:00Z.
    const NOON: i64 = 1_798_106_400_000;

    fn at(now: i64, offset: i64) -> Moment {
        Moment { now, offset }
    }

    #[test]
    fn the_last_03_00_is_today_or_yesterday_on_the_clock_of_the_computer() {
        let day = NOON - 10 * HOUR;
        assert_eq!(at(NOON, 0).last_due(), day + AT);
        assert_eq!(at(day + 2 * HOUR, 0).last_due(), day - DAY + AT);
        assert_eq!(at(day + AT, 0).last_due(), day + AT);
        let plus7 = at(NOON, 7 * 3600);
        assert_eq!(plus7.last_due(), day + AT - 7 * HOUR);
        let minus5 = at(NOON, -5 * 3600);
        assert_eq!(minus5.last_due(), day + AT + 5 * HOUR - DAY + DAY);
    }

    #[test]
    fn the_wait_ends_a_second_after_the_next_03_00() {
        let day = NOON - 10 * HOUR;
        let wait = at(day + 2 * HOUR, 0).wait();
        assert_eq!(
            wait,
            Duration::from_millis(u64::try_from(HOUR + LATE).unwrap())
        );
        let after = at(day + AT + LATE, 0).wait();
        assert_eq!(after, Duration::from_millis(u64::try_from(DAY).unwrap()));
    }

    #[test]
    fn a_copy_is_missed_when_none_is_newer_than_the_last_03_00() {
        let moment = at(NOON, 0);
        let due = moment.last_due();
        assert!(moment.missed(None));
        assert!(moment.missed(Some(due - 1)));
        assert!(!moment.missed(Some(due)));
        assert!(!moment.missed(Some(due + HOUR)));
    }

    #[test]
    fn the_clock_of_the_computer_is_a_moment_of_now() {
        let moment = system_clock();
        assert!(moment.now > 1_700_000_000_000);
        assert!(moment.offset.abs() <= 24 * 3600);
    }

    use tokio::sync::watch;
    use tokio::time::Instant;

    async fn made_in(home: &std::path::Path, folder: PathBuf, clock: Clock) -> (Daily, Arc<Log>) {
        let pool = xd_store_kit::open(&home.join("engine.db")).await.unwrap();
        let log = Arc::new(Log::open(&home.join("logs")).unwrap());
        let daily = Daily {
            pool,
            folder,
            log: log.clone(),
            clock,
        };
        (daily, log)
    }

    type Clock = Arc<dyn Fn() -> Moment + Send + Sync>;

    /// The clock of a computer at 02:00 UTC that goes with the (paused) time of the test.
    fn clock_at_two() -> Clock {
        let base = Instant::now();
        let day = NOON - 10 * HOUR + 2 * HOUR;
        Arc::new(move || at(day + i64::try_from(base.elapsed().as_millis()).unwrap(), 0))
    }

    #[tokio::test(start_paused = true)]
    async fn a_missed_copy_is_made_at_start_and_one_every_03_00_until_stop() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("backups");
        let (daily, _) = made_in(dir.path(), folder.clone(), clock_at_two()).await;
        let (stop, rx) = watch::channel(false);
        let task = tokio::spawn(daily.run(Stop(rx)));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(xd_store_kit::list(&folder).unwrap().len(), 1);
        tokio::time::sleep(Duration::from_secs(3600 + 2)).await;
        assert_eq!(xd_store_kit::list(&folder).unwrap().len(), 2);
        assert!(
            xd_store_kit::list(&folder)
                .unwrap()
                .iter()
                .all(|s| s.automatic)
        );
        stop.send(true).unwrap();
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn no_copy_is_made_at_start_when_the_last_03_00_has_one() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("backups");
        let now = system_clock().now;
        let (daily, _) = made_in(dir.path(), folder.clone(), Arc::new(move || at(now, 0))).await;
        xd_store_kit::copy(&daily.pool, &folder, 7, true)
            .await
            .unwrap();
        xd_store_kit::copy(&daily.pool, &folder, 7, false)
            .await
            .unwrap();
        let (stop, rx) = watch::channel(false);
        let task = tokio::spawn(daily.run(Stop(rx)));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(xd_store_kit::list(&folder).unwrap().len(), 2);
        stop.send(true).unwrap();
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_copy_that_fails_is_logged_with_its_code_only() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("backups");
        std::fs::write(&folder, "a file").unwrap();
        let (daily, _) = made_in(dir.path(), folder, clock_at_two()).await;
        let (stop, rx) = watch::channel(false);
        let task = tokio::spawn(daily.run(Stop(rx)));
        tokio::time::sleep(Duration::from_millis(100)).await;
        stop.send(true).unwrap();
        task.await.unwrap();
        let text = std::fs::read_to_string(dir.path().join("logs").join("engine.log")).unwrap();
        assert!(
            text.contains("backup failed") && text.contains("store.failed"),
            "{text}"
        );
    }
}
