//! `kill_tree`, `tree_memory_mib` and `processes` on a real program that starts two children.
//!
//! The test program is this very test file: with `XD_TREE_ROLE` set, the tests `helper_parent`
//! and `helper_child` do not end at once but start the tree or wait. Without it they pass.
use std::env;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};
use xd_platform_os::fake::FakeProcesses;
use xd_platform_os::{Process, Processes, SystemProcesses, kill_tree, processes, tree_memory_mib};

const ROLE: &str = "XD_TREE_ROLE";

#[test]
fn helper_parent() {
    if env::var(ROLE).as_deref() != Ok("parent") {
        return;
    }
    let marker = env::var("XD_TREE_MARKER").unwrap();
    let _children: Vec<Child> = (0..2)
        .map(|_| spawn("child", &marker, "helper_child"))
        .collect();
    sleep(Duration::from_secs(120));
}

#[cfg(unix)]
#[test]
fn helper_exiting_leader() {
    if env::var(ROLE).as_deref() != Ok("exiting_leader") {
        return;
    }
    let marker = env::var("XD_TREE_MARKER").unwrap();
    let _children: Vec<Child> = vec![spawn_in_group("child", &marker, "helper_child", false)];
}

#[test]
fn helper_child() {
    if env::var(ROLE).as_deref() == Ok("child") {
        sleep(Duration::from_secs(120));
    }
}

fn spawn(role: &str, marker: &str, test: &str) -> Child {
    spawn_in_group(role, marker, test, true)
}

fn spawn_in_group(role: &str, marker: &str, test: &str, own_group: bool) -> Child {
    let mut command = Command::new(env::current_exe().unwrap());
    command
        .args(["--exact", test, "--nocapture", "--test-threads=1", marker])
        .env(ROLE, role)
        .env("XD_TREE_MARKER", marker);
    if !own_group {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    }
    #[cfg(unix)]
    if own_group {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command.spawn().unwrap()
}

fn marked(marker: &str) -> Vec<Process> {
    processes()
        .into_iter()
        .filter(|process| process.command.contains(marker))
        .collect()
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out: {what}"
        );
        sleep(Duration::from_millis(50));
    }
}

fn marker(name: &str) -> String {
    format!("xd-tree-test-{name}-{}", std::process::id())
}

#[test]
fn kill_tree_ends_the_program_and_both_children_and_memory_sums_them() {
    let marker = marker("kill");
    let mut parent = spawn("parent", &marker, "helper_parent");
    wait_for("three processes", || marked(&marker).len() == 3);

    let all = marked(&marker);
    let children: Vec<u32> = all
        .iter()
        .filter(|process| process.pid != parent.id())
        .map(|process| process.pid)
        .collect();
    let whole = tree_memory_mib(parent.id()).unwrap();
    let parts: u64 = children
        .iter()
        .map(|pid| tree_memory_mib(*pid).unwrap())
        .sum();
    assert_eq!(children.len(), 2);
    assert!(
        whole >= parts,
        "the tree {whole} is at least its two children {parts}"
    );

    kill_tree(parent.id()).unwrap();
    parent.wait().unwrap();
    wait_for("no process left", || marked(&marker).is_empty());
    assert_eq!(tree_memory_mib(parent.id()), None);
    assert!(
        kill_tree(parent.id()).is_ok(),
        "a process that is gone is no error"
    );
}

#[cfg(unix)]
#[test]
fn kill_tree_ends_group_children_after_the_leader_was_reaped() {
    let marker = marker("reaped-leader");
    let mut leader = spawn("exiting_leader", &marker, "helper_exiting_leader");
    let leader_pid = leader.id();
    assert!(leader.wait().unwrap().success());
    wait_for("child survives the reaped leader", || {
        marked(&marker)
            .iter()
            .any(|process| process.pid != leader_pid)
    });
    assert_eq!(tree_memory_mib(leader_pid), None);

    kill_tree(leader_pid).unwrap();
    wait_for("no process left after kill_tree on reaped leader", || {
        marked(&marker).is_empty()
    });
    assert!(kill_tree(u32::MAX).is_ok());
}

#[test]
fn a_process_that_is_gone_has_no_memory_and_the_list_names_the_live_ones() {
    let marker = marker("gone");
    let mut child = spawn("child", &marker, "helper_child");
    wait_for("the child shows", || !marked(&marker).is_empty());
    assert!(
        marked(&marker)
            .iter()
            .any(|process| process.pid == child.id())
    );
    kill_tree(child.id()).unwrap();
    child.wait().unwrap();
    assert_eq!(tree_memory_mib(child.id()), None);
}

#[test]
fn the_system_adapter_and_the_fake_answer_the_same_questions() {
    let own = std::process::id();
    // The number is in whole MiB: a small program may round down to 0.
    assert!(SystemProcesses.tree_memory_mib(own).is_some());
    let fake = FakeProcesses::answering([Some(1023), None]);
    assert_eq!(fake.tree_memory_mib(7), Some(1023));
    assert_eq!(fake.tree_memory_mib(7), None);
    assert_eq!(fake.tree_memory_mib(7), None);
    fake.kill_tree(7).unwrap();
    assert_eq!(*fake.killed.lock().unwrap(), [7]);
    let mut child = spawn("child", &marker("adapter"), "helper_child");
    SystemProcesses.kill_tree(child.id()).unwrap();
    child.wait().unwrap();
}
