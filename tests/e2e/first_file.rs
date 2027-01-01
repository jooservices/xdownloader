//! The whole chain as a user runs it: `xdl` talks to the API of the engine, the engine loads the
//! file from the fake server, and the right file lies in the download folder.
//!
//! The programs are the real ones, each with the home folder of the test: no state is shared with
//! the computer that runs the test.
mod support;

use support::{PATH, SIZE, Valve, World, coverage};
use xd_test_kit::Act;

const MIB: u64 = 1024 * 1024;

#[tokio::test]
async fn add_wait_gives_the_right_file() {
    let mut world = World::new().await;
    world.start_engine().await;
    let run = world.xdl(&["add", &world.link(), "--wait"]).await;
    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(world.saved(), world.sha256);
    let id = World::id_of(&run);
    let item = world.item(&id).await;
    assert_eq!(item["state"], "completed");
    assert_eq!(item["done"], SIZE);
    let partial = world.downloads().join("Khác").join("a.bin.dang-tai");
    assert!(!partial.exists(), "the unfinished file is gone");
}

#[tokio::test]
async fn pause_and_resume_request_only_missing_bytes() {
    let mut world = World::new().await;
    let valve = Valve::start(&world.server, 100_000_000).await;
    world.start_engine().await;
    let run = world
        .xdl(&["add", &format!("{}{PATH}", valve.url), "--connections", "1"])
        .await;
    assert_eq!(run.code, 0, "{}", run.err);
    let id = World::id_of(&run);
    valve.closed().await;
    world.wait_done_at_least(&id, 64 * MIB).await;
    assert_eq!(world.xdl(&["pause", &id]).await.code, 0);
    let paused = world.wait_for(&id, "paused").await;
    let done = paused["done"].as_u64().unwrap();
    assert!(done > 64 * MIB && done <= 100_000_000, "{done}");
    valve.open();
    assert_eq!(world.xdl(&["resume", &id]).await.code, 0);
    world.wait_for(&id, "completed").await;
    assert_eq!(world.saved(), world.sha256);
    let (union, overlap) = coverage(&world.requested());
    assert_eq!(union, SIZE, "the requests cover the file");
    assert!(overlap < 64 * MIB, "{overlap} bytes were asked twice");
}

#[tokio::test]
async fn a_cut_is_reported_and_resume_completes() {
    let mut world = World::new().await;
    world.server.script(PATH, vec![Act::CutAfter(50_000_000)]);
    world.start_engine().await;
    let run = world.xdl(&["add", &world.link(), "--wait"]).await;
    assert_eq!(run.code, 1, "{}", run.err);
    assert!(run.err.contains("source.interrupted"), "{}", run.err);
    let id = World::id_of(&run);
    let failed = world.item(&id).await;
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["failure"]["code"], "source.interrupted");
    world.server.script(PATH, vec![Act::Serve]);
    assert_eq!(world.xdl(&["resume", &id]).await.code, 0);
    world.wait_for(&id, "completed").await;
    assert_eq!(world.saved(), world.sha256);
    let (union, _) = coverage(&world.requested());
    assert_eq!(union, SIZE);
}

#[tokio::test]
async fn a_killed_engine_goes_on_from_its_mark() {
    let mut world = World::new().await;
    let valve = Valve::start(&world.server, 100_000_000).await;
    world.start_engine().await;
    let run = world
        .xdl(&["add", &format!("{}{PATH}", valve.url), "--connections", "1"])
        .await;
    assert_eq!(run.code, 0, "{}", run.err);
    let id = World::id_of(&run);
    valve.closed().await;
    world.wait_done_at_least(&id, 64 * MIB).await;
    world.kill_engine().await;
    valve.open();
    world.start_engine().await;
    world.wait_for(&id, "completed").await;
    assert_eq!(world.saved(), world.sha256);
    let asked = world.requested();
    assert_eq!(coverage(&asked).0, SIZE);
    // The part that was loading when the engine died is asked again from its mark, and nothing
    // before it: the first part was marked when it was complete.
    let again = asked.last().unwrap();
    assert!(again.start >= 64 * MIB, "{again:?}");
    assert_eq!(
        asked.iter().filter(|r| r.start == 0 && r.end > 1).count(),
        1
    );
}

#[tokio::test]
async fn the_bytes_that_came_before_the_data_stopped_are_marked() {
    const HELD: u64 = 40_000_000;
    let mut world = World::new().await;
    let valve = Valve::start(&world.server, HELD).await;
    world.start_engine().await;
    let run = world
        .xdl(&["add", &format!("{}{PATH}", valve.url), "--connections", "1"])
        .await;
    assert_eq!(run.code, 0, "{}", run.err);
    let id = World::id_of(&run);
    valve.closed().await;
    // Less than 64 MiB came and less than two seconds went by while it came, and then nothing
    // comes: the mark still has to hold what is on the disk.
    // The valve counts the head of the answer too, so the body is a little less than HELD.
    world.wait_done_at_least(&id, HELD - 1_000).await;
    let marked = world.item(&id).await["done"].as_u64().unwrap();
    world.kill_engine().await;
    valve.open();
    world.start_engine().await;
    world.wait_for(&id, "completed").await;
    assert_eq!(world.saved(), world.sha256);
    let asked = world.requested();
    assert_eq!(coverage(&asked).0, SIZE);
    // The part that was loading is asked again from the mark, and nothing before it.
    assert!(asked.iter().any(|r| r.start == marked), "{asked:?}");
    assert_eq!(
        asked.iter().filter(|r| r.start == 0 && r.end > 1).count(),
        1,
        "{asked:?}"
    );
}
