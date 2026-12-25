//! Which waiting downloads start now: limits per queue and per site.
use crate::control::{Snapshot, State};
use std::cmp::Reverse;
use std::collections::BTreeMap;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::State;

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
}
