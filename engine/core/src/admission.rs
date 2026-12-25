//! Which waiting downloads start now: limits per queue and per site.
use crate::control::Snapshot;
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

/// Queue id and lower-case site of a download.
fn key(snapshot: &Snapshot) -> (String, String) {
    let queue = snapshot.plan.queue.as_deref().unwrap_or(MAIN);
    (queue.to_owned(), snapshot.request.site().to_lowercase())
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
}
