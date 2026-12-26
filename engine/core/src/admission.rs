//! Which waiting downloads start now: limits per queue and per site.
use crate::control::{ControlError, Desired, Downloads, Query, Snapshot, State};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// Limits of the queues. A queue or site without an entry has no limit of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// Files at once over all queues.
    pub total: u16,
    /// Files at once per queue; keys are queue ids.
    pub queues: BTreeMap<String, u16>,
    /// Files at once per site inside a queue; keys are queue ids.
    pub per_site: BTreeMap<String, u16>,
}

/// Smallest and largest number of files a limit may allow.
const RANGE: std::ops::RangeInclusive<u16> = 1..=50;
/// Id of the queue a download is in when its plan names none.
const MAIN: &str = "main";

/// Checks the limits of a queue. The error is the name of the field that is wrong.
pub fn valid(files_at_once: u16, per_site: Option<u16>) -> Result<(), &'static str> {
    if !RANGE.contains(&files_at_once) {
        return Err("files_at_once");
    }
    match per_site {
        Some(n) if !RANGE.contains(&n) => Err("per_site"),
        _ => Ok(()),
    }
}

/// Files running now, counted over everything, per queue and per site of a queue.
#[derive(Default)]
struct Counts {
    all: usize,
    queues: BTreeMap<String, usize>,
    sites: BTreeMap<(String, String), usize>,
}

impl Counts {
    fn add(&mut self, key: &(String, String)) {
        self.all += 1;
        *self.queues.entry(key.0.clone()).or_default() += 1;
        *self.sites.entry(key.clone()).or_default() += 1;
    }
    fn allows(&self, key: &(String, String), limits: &Limits) -> bool {
        self.all < usize::from(limits.total)
            && below(self.queues.get(&key.0), limits.queues.get(&key.0))
            && below(self.sites.get(key), limits.per_site.get(&key.0))
    }
}

/// `true` when the count is under the limit; no limit allows everything.
fn below(count: Option<&usize>, limit: Option<&u16>) -> bool {
    limit.is_none_or(|l| count.copied().unwrap_or(0) < usize::from(*l))
}

/// Id of the queue a download is in.
pub fn queue_of(snapshot: &Snapshot) -> &str {
    snapshot.plan.queue.as_deref().unwrap_or(MAIN)
}

/// Queue id and lower-case site of a download.
fn key(snapshot: &Snapshot) -> (String, String) {
    (
        queue_of(snapshot).to_owned(),
        snapshot.request.site().to_lowercase(),
    )
}

/// Puts the waiting downloads in the order they start: a higher priority first, then the place the
/// user gave (`place` maps a download id to it; one without a place comes after the placed ones),
/// then the one that was added first. A priority only changes the order; it never pauses a file.
pub fn order(items: &mut [Snapshot], place: &BTreeMap<String, u32>) {
    items.sort_by_cached_key(|s| {
        let place = place.get(&s.id).copied().unwrap_or(u32::MAX);
        (Reverse(s.plan.priority), place, s.added_at, s.id.clone())
    });
}

/// Ids of the downloads an urgent one pauses: those of `running` that run or wait, except itself.
/// The caller gives only the downloads of the queue of the urgent one. A download that the user
/// paused is not in the answer, because it does not run.
pub fn to_pause(urgent: &str, running: &[Snapshot]) -> Vec<String> {
    let active = |s: &&Snapshot| matches!(s.state, State::Running | State::Queued);
    let others = running.iter().filter(|s| s.id != urgent);
    others.filter(active).map(|s| s.id.clone()).collect()
}

/// Ids of the downloads that the urgent one `ended` paused, that is, those with `paused_by` set to
/// it. A download the user paused has no `paused_by` and is never in the answer.
pub fn to_wake(ended: &str, all: &[Snapshot]) -> Vec<String> {
    let paused = |s: &&Snapshot| s.paused_by.as_deref() == Some(ended);
    all.iter().filter(paused).map(|s| s.id.clone()).collect()
}

/// Ids of the waiting downloads to start now, in the order given. Pure: it looks only at its arguments.
pub fn start(waiting: &[Snapshot], running: &[Snapshot], limits: &Limits) -> Vec<String> {
    let mut counts = Counts::default();
    for snapshot in running {
        counts.add(&key(snapshot));
    }
    let mut ids = Vec::new();
    for snapshot in waiting {
        let key = key(snapshot);
        if counts.allows(&key, limits) {
            counts.add(&key);
            ids.push(snapshot.id.clone());
        }
    }
    ids
}

/// What the end of a file does to its queue. It comes from `Extras.stop_queue_after`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    /// The queue goes on with the next file.
    Continue,
    /// The queue is paused: nothing new starts from it until the user resumes it.
    StopQueue,
}

impl From<bool> for After {
    fn from(stop_queue_after: bool) -> Self {
        if stop_queue_after {
            After::StopQueue
        } else {
            After::Continue
        }
    }
}

/// `Queue.paused` of a queue after one of its files finished: a marked file pauses it, and a queue
/// that was paused stays paused.
pub fn queue_paused(paused: bool, after: After) -> bool {
    paused || after == After::StopQueue
}

/// Like [`start`], but nothing starts from a queue in `paused_queues`. Its running files still
/// count against the limits.
pub fn start_unless_paused(
    waiting: &[Snapshot],
    running: &[Snapshot],
    limits: &Limits,
    paused_queues: &BTreeSet<String>,
) -> Vec<String> {
    let open: Vec<Snapshot> = waiting
        .iter()
        .filter(|s| !paused_queues.contains(queue_of(s)))
        .cloned()
        .collect();
    start(&open, running, limits)
}

/// Every download that matches the query, from all pages. The cursor `next` replaces `skip`.
async fn every(downloads: &dyn Downloads, mut query: Query) -> Vec<Snapshot> {
    let mut all = Vec::new();
    loop {
        let page = downloads.list(query.clone()).await;
        all.extend(page.items);
        let Some(next) = page.next else {
            return all;
        };
        query.skip = 0;
        query.after = Some(next);
    }
}

/// Gives the wish `desired` to every download that matches `query` and answers once per id, in the
/// order of the list. One that is gone, or refuses, does not stop the others.
///
/// `Paused` pauses everything, also what an urgent download paused (it is then the wish of the
/// user). `Running` leaves alone what an urgent download paused (`paused_by` set): the urgent
/// logic wakes it when the urgent one ends. Its answer is `Ok` and nothing is sent.
pub async fn set_all(
    downloads: &dyn Downloads,
    query: Query,
    desired: Desired,
) -> Vec<(String, Result<(), ControlError>)> {
    let mut results = Vec::new();
    for s in every(downloads, query).await {
        let leave = desired == Desired::Running && s.paused_by.is_some();
        let result = if leave {
            Ok(())
        } else {
            downloads.set(&s.id, desired, None).await
        };
        results.push((s.id, result));
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{Page, State};
    use std::sync::Mutex;

    fn dl(id: &str, queue: Option<&str>, link: &str) -> Snapshot {
        let mut s = Snapshot {
            id: id.into(),
            name: "n".into(),
            target: Default::default(),
            request: Default::default(),
            desired: crate::control::Desired::Running,
            state: crate::control::State::Queued,
            hold: None,
            paused_by: None,
            done: 0,
            size: None,
            owner: "local".into(),
            by: "user".into(),
            group: None,
            plan: Default::default(),
            failure: None,
            added_at: 0,
            revision: 1,
        };
        s.plan.queue = queue.map(Into::into);
        s.request.link = link.into();
        s
    }
    fn limits(total: u16, queue: u16, site: u16) -> Limits {
        Limits {
            total,
            queues: [("main".to_owned(), queue)].into(),
            per_site: [("main".to_owned(), site)].into(),
        }
    }
    fn five() -> Vec<Snapshot> {
        (1..=5)
            .map(|n| dl(&format!("dl_{n}"), None, &format!("https://a.com/f{n}")))
            .collect()
    }

    #[test]
    fn ac1_site_limit_of_two_starts_the_first_two() {
        assert_eq!(start(&five(), &[], &limits(10, 3, 2)), ["dl_1", "dl_2"]);
    }
    #[test]
    fn ac2_zero_and_fifty_one_are_refused() {
        assert_eq!(valid(0, None), Err("files_at_once"));
        assert_eq!(valid(51, None), Err("files_at_once"));
        assert_eq!(valid(1, Some(50)), Ok(()));
        assert_eq!(valid(50, None), Ok(()));
        assert_eq!(valid(3, Some(0)), Err("per_site"));
        assert_eq!(valid(3, Some(51)), Err("per_site"));
    }
    #[test]
    fn running_files_count_against_queue_and_site() {
        let running = [dl("dl_r", None, "https://a.com/x")];
        assert_eq!(start(&five(), &running, &limits(10, 3, 2)), ["dl_1"]);
        let full = [
            dl("r1", None, "https://b.com/x"),
            dl("r2", None, "https://c.com/x"),
            dl("r3", None, "https://d.com/x"),
        ];
        assert!(start(&five(), &full, &limits(10, 3, 2)).is_empty());
    }
    #[test]
    fn a_blocked_site_does_not_block_the_others() {
        let waiting = [
            dl("a1", None, "https://a.com/1"),
            dl("a2", None, "https://a.com/2"),
            dl("b1", None, "https://B.com/1"),
            dl("b2", None, "https://b.com/2"),
        ];
        assert_eq!(start(&waiting, &[], &limits(10, 3, 1)), ["a1", "b1"]);
    }
    #[test]
    fn total_limit_covers_all_queues() {
        let waiting = [
            dl("m", None, "https://a.com/1"),
            dl("o", Some("other"), "https://b.com/1"),
        ];
        let l = Limits {
            total: 1,
            ..Limits::default()
        };
        assert_eq!(start(&waiting, &[], &l), ["m"]);
        let l = Limits {
            total: 2,
            ..Limits::default()
        };
        assert_eq!(start(&waiting, &[], &l), ["m", "o"]);
    }
    #[test]
    fn queues_are_counted_separately() {
        let waiting = [
            dl("m", None, "https://a.com/1"),
            dl("o1", Some("other"), "https://a.com/2"),
            dl("o2", Some("other"), "https://a.com/3"),
        ];
        let mut l = limits(10, 1, 1);
        l.queues.insert("other".into(), 2);
        assert_eq!(start(&waiting, &[], &l), ["m", "o1", "o2"]);
    }

    fn placed(items: &[(&str, u32)]) -> BTreeMap<String, u32> {
        items.iter().map(|(id, n)| ((*id).to_owned(), *n)).collect()
    }
    fn ids(items: &[Snapshot]) -> Vec<&str> {
        items.iter().map(|s| s.id.as_str()).collect()
    }

    #[test]
    fn ac2_a_saved_order_decides_which_file_starts_next() {
        let mut waiting: Vec<Snapshot> = (1..=3)
            .map(|n| dl(&n.to_string(), None, "https://a.com/f"))
            .collect();
        order(&mut waiting, &placed(&[("3", 0), ("1", 1), ("2", 2)]));
        assert_eq!(ids(&waiting), ["3", "1", "2"]);
        let limits = Limits {
            total: 1,
            ..Limits::default()
        };
        assert_eq!(start(&waiting, &[], &limits), ["3"]);
    }
    #[test]
    fn a_higher_priority_comes_first_and_the_place_decides_inside_a_priority() {
        let mut waiting: Vec<Snapshot> = ["low", "normal", "high_b", "high_a"]
            .iter()
            .map(|id| dl(id, None, "https://a.com/f"))
            .collect();
        waiting[0].plan.priority = -1;
        waiting[2].plan.priority = 1;
        waiting[3].plan.priority = 1;
        let place = placed(&[("low", 0), ("normal", 1), ("high_b", 3), ("high_a", 2)]);
        order(&mut waiting, &place);
        assert_eq!(ids(&waiting), ["high_a", "high_b", "normal", "low"]);
    }
    #[test]
    fn a_file_without_a_place_comes_after_the_placed_ones_and_then_the_older_one_first() {
        let mut waiting = vec![
            dl("new", None, "https://a.com/f"),
            dl("old", None, "https://a.com/f"),
            dl("placed", None, "https://a.com/f"),
            dl("same_b", None, "https://a.com/f"),
            dl("same_a", None, "https://a.com/f"),
        ];
        waiting[0].added_at = 20;
        waiting[1].added_at = 10;
        waiting[3].added_at = 30;
        waiting[4].added_at = 30;
        order(&mut waiting, &placed(&[("placed", 9)]));
        assert_eq!(ids(&waiting), ["placed", "old", "new", "same_a", "same_b"]);
    }
    #[test]
    fn a_priority_only_changes_the_order_and_the_running_file_keeps_its_slot() {
        let running = [dl("run", None, "https://b.com/1")];
        let mut waiting = [
            dl("lo", None, "https://a.com/1"),
            dl("hi", None, "https://a.com/2"),
        ];
        waiting[1].plan.priority = 1;
        order(&mut waiting, &BTreeMap::new());
        assert_eq!(start(&waiting, &running, &limits(10, 2, 2)), ["hi"]);
        assert_eq!(start(&waiting, &running, &limits(10, 3, 2)), ["hi", "lo"]);
    }
    #[test]
    fn an_urgent_download_pauses_those_that_run_or_wait_and_nothing_else() {
        let mut running = dl("a", None, "https://a.com/1");
        running.state = State::Running;
        let waiting = dl("b", None, "https://a.com/2");
        let mut user_paused = dl("c", None, "https://a.com/3");
        user_paused.state = State::Paused;
        let mut held = dl("h", None, "https://a.com/4");
        held.state = State::Held;
        let urgent = dl("d", None, "https://a.com/5");
        let all = [running, waiting, user_paused, held, urgent];
        assert_eq!(to_pause("d", &all), ["a", "b"]);
    }
    #[test]
    fn only_the_downloads_that_the_urgent_one_paused_wake() {
        let mut by_d = dl("a", None, "https://a.com/1");
        by_d.paused_by = Some("d".into());
        let mut by_e = dl("b", None, "https://a.com/2");
        by_e.paused_by = Some("e".into());
        let by_user = dl("c", None, "https://a.com/3");
        let all = [by_d, by_e, by_user];
        assert_eq!(to_wake("d", &all), ["a"]);
        assert_eq!(to_wake("e", &all), ["b"]);
        assert!(to_wake("nobody", &all).is_empty());
    }
    #[test]
    fn the_queue_of_a_download_is_main_when_its_plan_names_none() {
        assert_eq!(queue_of(&dl("a", None, "https://a.com/1")), "main");
        assert_eq!(
            queue_of(&dl("a", Some("night"), "https://a.com/1")),
            "night"
        );
    }

    /// Ten-like list with pages of three; `gone` ids are removed after the list was read.
    struct Fake {
        items: Vec<Snapshot>,
        gone: Vec<String>,
        set: Mutex<Vec<(String, Desired)>>,
        pages: Mutex<Vec<(Option<String>, u32)>>,
    }
    impl Fake {
        fn new(items: Vec<Snapshot>, gone: &[&str]) -> Self {
            Fake {
                items,
                gone: gone.iter().map(|s| (*s).to_owned()).collect(),
                set: Mutex::default(),
                pages: Mutex::default(),
            }
        }
    }
    #[async_trait::async_trait]
    impl Downloads for Fake {
        async fn add(&self, _: crate::control::New) -> Result<String, ControlError> {
            unreachable!()
        }
        async fn set(&self, id: &str, d: Desired, rev: Option<u64>) -> Result<(), ControlError> {
            assert_eq!(rev, None);
            if self.gone.iter().any(|g| g == id) {
                return Err(ControlError::NotFound);
            }
            self.set.lock().unwrap().push((id.to_owned(), d));
            Ok(())
        }
        async fn hold(&self, _: &str, _: crate::control::Failure) -> Result<(), ControlError> {
            unreachable!()
        }
        async fn clear(&self, _: &str, _: &str) -> Result<(), ControlError> {
            unreachable!()
        }
        async fn patch(
            &self,
            _: &str,
            _: crate::control::Patch,
            _: Option<u64>,
        ) -> Result<(), ControlError> {
            unreachable!()
        }
        async fn remove(
            &self,
            _: &str,
            _: Option<crate::files::Removal>,
            _: Option<u64>,
        ) -> Result<(), ControlError> {
            unreachable!()
        }
        async fn get(&self, _: &str) -> Option<Snapshot> {
            unreachable!()
        }
        async fn list(&self, q: Query) -> Page {
            self.pages.lock().unwrap().push((q.after.clone(), q.skip));
            let from: usize = q.after.as_deref().map_or(0, |a| a.parse().unwrap());
            let to = (from + 3).min(self.items.len());
            Page {
                items: self.items[from..to].to_vec(),
                next: (to < self.items.len()).then(|| to.to_string()),
            }
        }
    }
    fn many(n: usize) -> Vec<Snapshot> {
        (0..n)
            .map(|i| dl(&format!("dl_{i}"), None, "https://a.com/f"))
            .collect()
    }
    fn query_with_skip() -> Query {
        Query {
            skip: 5,
            ..Query::default()
        }
    }

    #[test]
    fn ac1_queue_1_2_3_with_the_mark_on_2_stops_after_2_and_3_stays_queued() {
        let limits = limits(10, 3, 3);
        let queue = "main";
        let files = [
            dl("1", None, "https://a.com/1"),
            dl("2", None, "https://a.com/2"),
            dl("3", None, "https://a.com/3"),
        ];
        let paused_queues = |paused: bool| -> BTreeSet<String> {
            [queue.to_owned()].into_iter().filter(|_| paused).collect()
        };

        // File 1 has no mark: the queue stays open and the next file may start.
        let paused = queue_paused(false, After::from(false));
        assert!(!paused);
        assert_eq!(
            start_unless_paused(&files[1..], &[], &limits, &paused_queues(paused)),
            ["2", "3"]
        );

        // File 2 has the mark: when it completes the queue is paused.
        let paused = queue_paused(paused, After::from(true));
        assert!(paused);

        // File 3 stays queued and nothing starts from the paused queue.
        assert_eq!(files[2].state, State::Queued);
        assert!(start_unless_paused(&files[2..], &[], &limits, &paused_queues(paused)).is_empty());
    }
    #[test]
    fn ac1_an_unmarked_file_leaves_the_queue_as_it_was() {
        assert_eq!(After::from(false), After::Continue);
        assert!(!queue_paused(false, After::Continue));
        assert!(queue_paused(true, After::Continue));
        assert!(queue_paused(true, After::StopQueue));
    }
    #[test]
    fn ac1_only_the_stopped_queue_stops_and_its_running_files_still_count() {
        let waiting = [
            dl("m", None, "https://a.com/1"),
            dl("o", Some("other"), "https://b.com/1"),
        ];
        let running = [dl("r", Some("other"), "https://c.com/1")];
        let stopped: BTreeSet<String> = ["main".to_owned()].into();
        let l = Limits {
            total: 1,
            ..Limits::default()
        };
        assert!(start_unless_paused(&waiting, &running, &l, &stopped).is_empty());
        let l = Limits {
            total: 2,
            ..Limits::default()
        };
        assert_eq!(start_unless_paused(&waiting, &running, &l, &stopped), ["o"]);
    }
    #[tokio::test]
    async fn ac2_one_removed_download_is_named_and_the_nine_others_pause() {
        let fake = Fake::new(many(10), &["dl_4"]);
        let results = set_all(&fake, Query::default(), Desired::Paused).await;
        assert_eq!(results.len(), 10);
        let bad: Vec<_> = results.iter().filter(|(_, r)| r.is_err()).collect();
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].0, "dl_4");
        assert_eq!(bad[0].1, Err(ControlError::NotFound));
        let set = fake.set.lock().unwrap();
        assert_eq!(set.len(), 9);
        assert!(
            set.iter()
                .all(|(id, d)| id != "dl_4" && *d == Desired::Paused)
        );
    }
    #[tokio::test]
    async fn set_all_walks_every_page_with_the_cursor_and_no_skip() {
        let fake = Fake::new(many(7), &[]);
        let results = set_all(&fake, query_with_skip(), Desired::Paused).await;
        let ids: Vec<_> = results.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            ids,
            ["dl_0", "dl_1", "dl_2", "dl_3", "dl_4", "dl_5", "dl_6"]
        );
        assert!(results.iter().all(|(_, r)| r.is_ok()));
        let pages = fake.pages.lock().unwrap();
        assert_eq!(
            *pages,
            [
                (None, 5),
                (Some("3".to_owned()), 0),
                (Some("6".to_owned()), 0)
            ]
        );
    }
    #[tokio::test]
    async fn set_all_on_an_empty_list_answers_nothing() {
        let fake = Fake::new(vec![], &[]);
        assert!(
            set_all(&fake, Query::default(), Desired::Paused)
                .await
                .is_empty()
        );
    }
    #[tokio::test]
    async fn resume_all_does_not_wake_what_an_urgent_download_paused() {
        let mut items = many(3);
        items[1].paused_by = Some("dl_urgent".into());
        let fake = Fake::new(items, &[]);
        let results = set_all(&fake, Query::default(), Desired::Running).await;
        assert_eq!(results.len(), 3);
        assert!(results.iter().all(|(_, r)| r.is_ok()));
        let sent: Vec<String> = fake
            .set
            .lock()
            .unwrap()
            .iter()
            .map(|x| x.0.clone())
            .collect();
        assert_eq!(sent, ["dl_0", "dl_2"]);
    }
    #[tokio::test]
    async fn pause_all_pauses_the_user_paused_and_the_urgent_paused_alike() {
        let mut items = many(2);
        items[1].paused_by = Some("dl_urgent".into());
        let fake = Fake::new(items, &[]);
        set_all(&fake, Query::default(), Desired::Paused).await;
        assert_eq!(fake.set.lock().unwrap().len(), 2);
    }
}
