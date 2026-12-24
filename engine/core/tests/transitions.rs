//! AC1 of XDWL-99: `next` equals the table in `transitions.csv`, and no pair of state and signal is left out.

use xd_core::control::{Desired, Event, Failure, State};
use xd_core::source::Probe;
use xd_core::transition::{Effect, Goal, Next, Signal, next};

const TABLE: &str = include_str!("transitions.csv");
const STATES: [(&str, State); 6] = [
    ("held", State::Held),
    ("queued", State::Queued),
    ("running", State::Running),
    ("paused", State::Paused),
    ("completed", State::Completed),
    ("failed", State::Failed),
];
const SIGNALS: [&str; 10] = [
    "Start",
    "Stop",
    "Turn",
    "Hold",
    "Clear",
    "Probed",
    "Checkpoint",
    "Drained",
    "Finished",
    "Failed",
];
const WISHES: [(&str, Desired); 2] = [("running", Desired::Running), ("paused", Desired::Paused)];
const GOALS: [&str; 4] = ["none", "pause", "hold", "restart"];

struct Row {
    state: &'static str,
    signal: String,
    wish: String,
    goal: String,
    to: String,
    new_goal: String,
    effects: String,
}

fn rows() -> Vec<Row> {
    TABLE
        .lines()
        .skip(1)
        .map(|line| {
            let c: Vec<&str> = line.splitn(8, ',').collect();
            Row {
                state: STATES.iter().find(|s| s.0 == c[0]).expect("known state").0,
                signal: c[1].into(),
                wish: c[2].into(),
                goal: c[3].into(),
                to: c[4].into(),
                new_goal: c[5].into(),
                effects: c[6].into(),
            }
        })
        .collect()
}

fn state(name: &str) -> State {
    STATES.iter().find(|s| s.0 == name).expect("known state").1
}

fn signal(name: &str) -> Signal {
    match name {
        "Start" => Signal::Start,
        "Stop" => Signal::Stop,
        "Turn" => Signal::Turn,
        "Hold" => Signal::Hold(Failure::new("battery.low")),
        "Clear" => Signal::Clear,
        "Probed" => Signal::Probed(Probe {
            items: vec![],
            resumable: true,
        }),
        "Checkpoint" => Signal::Checkpoint,
        "Drained" => Signal::Drained,
        "Finished" => Signal::Finished,
        "Failed" => Signal::Failed(Failure::new("disk.full")),
        other => panic!("unknown signal {other}"),
    }
}

fn goal(kind: &str) -> Option<Goal> {
    match kind {
        "none" => None,
        "pause" => Some(Goal::Pause),
        "hold" => Some(Goal::Hold(Failure::new("old.reason"))),
        "restart" => Some(Goal::Restart),
        other => panic!("unknown goal {other}"),
    }
}

fn goal_kind(goal: Option<&Goal>) -> &'static str {
    match goal {
        None => "none",
        Some(Goal::Pause) => "pause",
        Some(Goal::Hold(_)) => "hold",
        Some(Goal::Restart) => "restart",
    }
}

fn effect_text(effect: &Effect) -> String {
    match effect {
        Effect::Probe => "Probe".into(),
        Effect::OpenWorkers => "OpenWorkers".into(),
        Effect::StopWorkers => "StopWorkers".into(),
        Effect::Save => "Save".into(),
        Effect::Publish => "Publish".into(),
        Effect::Tell(Event::Changed { .. }) => "Tell(Changed)".into(),
        Effect::Tell(Event::Completed { .. }) => "Tell(Completed)".into(),
        Effect::Tell(Event::Failed { .. }) => "Tell(Failed)".into(),
        Effect::Tell(_) => "Tell(other)".into(),
    }
}

fn shown(next: Next) -> String {
    match next {
        Next::Ignore => "ignore".into(),
        Next::Refuse(code) => format!("refuse {code}"),
        Next::To {
            state,
            goal,
            effects,
        } => {
            let effects: Vec<String> = effects.iter().map(effect_text).collect();
            format!(
                "{state:?}|{}|{}",
                goal_kind(goal.as_ref()),
                effects.join(" ")
            )
        }
    }
}

fn expected(row: &Row) -> String {
    if row.effects == "ignore" {
        return "ignore".into();
    }
    if let Some(code) = row.effects.strip_prefix("refuse ") {
        return format!("refuse {code}");
    }
    let new_goal = if row.new_goal.is_empty() {
        "none"
    } else {
        &row.new_goal
    };
    format!("{:?}|{new_goal}|{}", state(&row.to), row.effects)
}

fn matches(row: &Row, name: &str, signal: &str, wish: &str, goal: &str) -> bool {
    row.state == name
        && row.signal == signal
        && (row.wish.is_empty() || row.wish == wish)
        && (row.goal.is_empty() || row.goal == goal)
}

#[test]
fn the_table_has_77_rows() {
    assert_eq!(rows().len(), 77);
}

#[test]
fn next_equals_the_row_for_every_row_wish_and_goal() {
    for row in rows() {
        for (wish_name, wish) in WISHES {
            for goal_name in GOALS {
                if !matches(&row, row.state, &row.signal, wish_name, goal_name) {
                    continue;
                }
                let got = shown(next(
                    state(row.state),
                    wish,
                    goal(goal_name).as_ref(),
                    &signal(&row.signal),
                ));
                assert_eq!(
                    got,
                    expected(&row),
                    "{} {} wish {wish_name} goal {goal_name}",
                    row.state,
                    row.signal
                );
            }
        }
    }
}

#[test]
fn every_state_signal_wish_and_goal_is_in_exactly_one_row() {
    let all = rows();
    for (name, _) in STATES {
        for sig in SIGNALS {
            for (wish, _) in WISHES {
                for goal in GOALS {
                    let n = all
                        .iter()
                        .filter(|r| matches(r, name, sig, wish, goal))
                        .count();
                    assert_eq!(n, 1, "{name} {sig} wish {wish} goal {goal}");
                }
            }
        }
    }
}

#[test]
fn a_hold_in_a_running_download_keeps_the_new_reason_as_goal() {
    let got = next(
        State::Running,
        Desired::Running,
        Some(&Goal::Pause),
        &Signal::Hold(Failure::new("vpn.down")),
    );
    let Next::To { goal, .. } = got else {
        panic!("a transition is expected");
    };
    assert_eq!(goal, Some(Goal::Hold(Failure::new("vpn.down"))));
}

#[test]
fn a_checkpoint_keeps_the_reason_of_the_goal() {
    let old = Goal::Hold(Failure::new("quota.used"));
    let got = next(
        State::Running,
        Desired::Running,
        Some(&old),
        &Signal::Checkpoint,
    );
    let Next::To { goal, .. } = got else {
        panic!("a transition is expected");
    };
    assert_eq!(goal, Some(old));
}

#[test]
fn a_failure_is_told_with_its_code() {
    let got = next(
        State::Running,
        Desired::Running,
        None,
        &Signal::Failed(Failure::new("disk.full").with("free", 3)),
    );
    let Next::To { effects, .. } = got else {
        panic!("a transition is expected");
    };
    let told = effects.into_iter().find_map(|e| match e {
        Effect::Tell(Event::Failed { failure, .. }) => Some(failure),
        _ => None,
    });
    assert_eq!(told, Some(Failure::new("disk.full").with("free", 3)));
}

#[test]
fn signals_are_named_without_their_data() {
    for name in SIGNALS {
        assert_eq!(format!("{:?}", signal(name)), name);
    }
}

#[test]
fn only_signals_of_workers_carry_an_attempt() {
    let workers = ["Probed", "Checkpoint", "Drained", "Finished", "Failed"];
    for name in SIGNALS {
        assert_eq!(
            signal(name).from_worker(),
            workers.contains(&name),
            "{name}"
        );
    }
}
