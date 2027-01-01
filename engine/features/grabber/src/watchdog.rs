//! The memory watchdog: the physical memory of the whole browser tree, every 250 ms.
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{Instant, MissedTickBehavior, interval_at};
use xd_platform_os::Processes;

/// How often the tree is measured.
pub(crate) const TICK: Duration = Duration::from_millis(250);

/// How the watch ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The tree used this many MiB, more than the limit, and it was killed.
    Over(u64),
    /// The process is gone: there is nothing left to watch.
    Gone,
}

/// Measures the tree of `pid` every [`TICK`] until it is over `limit_mib` (then it is killed) or
/// gone. The number of the limit itself is allowed: only a bigger one kills.
pub(crate) async fn watch(processes: Arc<dyn Processes>, pid: u32, limit_mib: u64) -> Verdict {
    let mut ticks = interval_at(Instant::now() + TICK, TICK);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        let reader = Arc::clone(&processes);
        // Reading the list of processes takes a while: not on a thread of the runtime.
        let used = tokio::task::spawn_blocking(move || reader.tree_memory_mib(pid))
            .await
            .unwrap_or(None);
        match used {
            None => return Verdict::Gone,
            Some(mib) if mib > limit_mib => {
                // The scan kills the tree again when it ends; a failure here changes nothing.
                let _ = processes.kill_tree(pid);
                return Verdict::Over(mib);
            }
            Some(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xd_platform_os::fake::FakeProcesses;

    async fn run(answers: Vec<Option<u64>>) -> (Verdict, Vec<u32>, Duration) {
        let fake = Arc::new(FakeProcesses::answering(answers));
        let start = Instant::now();
        let verdict = watch(fake.clone(), 42, 1024).await;
        let killed = fake.killed.lock().unwrap().clone();
        (verdict, killed, start.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn only_more_than_the_limit_kills_the_tree() {
        let (verdict, killed, took) = run(vec![Some(1023), Some(1024), Some(1025)]).await;
        assert_eq!(verdict, Verdict::Over(1025));
        assert_eq!(killed, [42]);
        assert_eq!(took, TICK * 3);
    }

    #[tokio::test(start_paused = true)]
    async fn the_limit_itself_and_less_kill_nothing() {
        let (verdict, killed, took) = run(vec![Some(1023), Some(1024), None]).await;
        assert_eq!(verdict, Verdict::Gone);
        assert!(killed.is_empty());
        assert_eq!(took, TICK * 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_process_that_is_gone_ends_the_watch_without_a_failure() {
        let (verdict, killed, took) = run(vec![None]).await;
        assert_eq!(verdict, Verdict::Gone);
        assert!(killed.is_empty());
        assert_eq!(took, TICK);
    }
}
