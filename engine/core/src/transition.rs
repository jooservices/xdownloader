//! The table of one download: what happens next for each state and signal. Pure, so the table can be read and tested alone.
use crate::{
    control::{Desired, Event, Failure, State},
    source::Probe,
};

/// Something the engine does after a signal. The effects of a row are done in the order they are listed.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Ask the source for name, size and version.
    Probe,
    /// Start the workers that load the data.
    OpenWorkers,
    /// Tell the workers to end; data that is written stays.
    StopWorkers,
    /// Store the download and the events of the same step in one transaction.
    Save,
    /// Give the complete file its final name.
    Publish,
    /// Tell everybody. `next` knows neither the id nor the revision: the supervisor fills them in.
    Tell(Event),
}

/// What `next` answers.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// Go to this state with this goal and do these effects.
    To {
        /// The new state.
        state: State,
        /// What happens after the workers have ended; `None` for nothing.
        goal: Option<Goal>,
        /// What to do, in this order.
        effects: Vec<Effect>,
    },
    /// Nothing changes; the engine writes a debug line.
    Ignore,
    /// The command cannot be done; the code says why.
    Refuse(&'static str),
}

/// What happens after the workers have ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Goal {
    /// Become paused.
    Pause,
    /// Become held, with this reason.
    Hold(Failure),
    /// Become queued, to run again.
    Restart,
}

/// Something that happened to a download. Commands come from outside, the rest from the attempt that runs.
pub enum Signal {
    /// The user wants it to run.
    Start,
    /// The user wants it to stop.
    Stop,
    /// It is its turn in the queue.
    Turn,
    /// Something forbids it for now.
    Hold(Failure),
    /// The reason that forbade it is gone.
    Clear,
    /// The source answered.
    Probed(Probe),
    /// Data is on the disk and the mark may be saved.
    Checkpoint,
    /// All workers have ended.
    Drained,
    /// The file is complete.
    Finished,
    /// The attempt ended with a failure.
    Failed(Failure),
}
impl Signal {
    /// Name of the signal, without its data: a log never holds a reason or a link.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Start => "Start",
            Self::Stop => "Stop",
            Self::Turn => "Turn",
            Self::Hold(_) => "Hold",
            Self::Clear => "Clear",
            Self::Probed(_) => "Probed",
            Self::Checkpoint => "Checkpoint",
            Self::Drained => "Drained",
            Self::Finished => "Finished",
            Self::Failed(_) => "Failed",
        }
    }
    /// A signal of an attempt; one of an older attempt is dropped.
    pub fn from_worker(&self) -> bool {
        matches!(
            self,
            Self::Probed(_) | Self::Checkpoint | Self::Drained | Self::Finished | Self::Failed(_)
        )
    }
}
impl std::fmt::Debug for Signal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// What a download does next. `wish` is `Snapshot::desired`, `goal` is `None` when the workers have no order to end.
///
/// The table is the page Engine Rules, attached to the ticket as `transitions.csv`. In the states held, queued, paused, completed
/// and failed no worker runs, so the signals of a worker come from an ended attempt and are ignored.
pub fn next(state: State, wish: Desired, goal: Option<&Goal>, signal: &Signal) -> Next {
    match state {
        State::Held => held(wish, signal),
        State::Queued => queued(signal),
        State::Running => running(wish, goal, signal),
        State::Paused | State::Failed => idle(signal),
        State::Completed => completed(signal),
    }
}

fn to(state: State, effects: &[Effect]) -> Next {
    Next::To {
        state,
        goal: None,
        effects: effects.to_vec(),
    }
}

fn changed() -> Effect {
    Effect::Tell(Event::Changed {
        id: String::new(),
        revision: 0,
    })
}

fn save_and_tell() -> [Effect; 2] {
    [Effect::Save, changed()]
}

fn held(wish: Desired, signal: &Signal) -> Next {
    match (signal, wish) {
        (Signal::Start, _) => to(State::Held, &[Effect::Save]),
        (Signal::Stop, _) => to(State::Paused, &save_and_tell()),
        (Signal::Hold(_), _) => to(State::Held, &save_and_tell()),
        (Signal::Clear, Desired::Running) => to(State::Queued, &save_and_tell()),
        (Signal::Clear, Desired::Paused) => to(State::Paused, &save_and_tell()),
        _ => Next::Ignore,
    }
}

fn queued(signal: &Signal) -> Next {
    match signal {
        Signal::Stop => to(State::Paused, &save_and_tell()),
        Signal::Hold(_) => to(State::Held, &save_and_tell()),
        Signal::Turn => to(State::Running, &[Effect::Save, changed(), Effect::Probe]),
        _ => Next::Ignore,
    }
}

/// Paused and failed: only a start brings them back, and a failure is cleared by it.
fn idle(signal: &Signal) -> Next {
    match signal {
        Signal::Start => to(State::Queued, &save_and_tell()),
        _ => Next::Ignore,
    }
}

fn completed(signal: &Signal) -> Next {
    match signal {
        Signal::Start => Next::Refuse("download.completed"),
        _ => Next::Ignore,
    }
}

fn stay(goal: Goal, effects: &[Effect]) -> Next {
    Next::To {
        state: State::Running,
        goal: Some(goal),
        effects: effects.to_vec(),
    }
}

fn running(wish: Desired, goal: Option<&Goal>, signal: &Signal) -> Next {
    match signal {
        Signal::Start => start_running(goal),
        Signal::Stop => stay(Goal::Pause, &[Effect::StopWorkers]),
        Signal::Hold(reason) => stay(Goal::Hold(reason.clone()), &[Effect::StopWorkers]),
        Signal::Clear => clear_running(wish, goal),
        Signal::Probed(_) => probed(goal),
        Signal::Checkpoint => Next::To {
            state: State::Running,
            goal: goal.cloned(),
            effects: vec![Effect::Save],
        },
        Signal::Drained => drained(goal),
        Signal::Finished => to(
            State::Completed,
            &[Effect::Publish, Effect::Save, completed_event()],
        ),
        Signal::Failed(failure) => to(
            State::Failed,
            &[Effect::StopWorkers, Effect::Save, failed_event(failure)],
        ),
        Signal::Turn => Next::Ignore,
    }
}

fn completed_event() -> Effect {
    Effect::Tell(Event::Completed { id: String::new() })
}

fn failed_event(failure: &Failure) -> Effect {
    Effect::Tell(Event::Failed {
        id: String::new(),
        failure: failure.clone(),
    })
}

fn start_running(goal: Option<&Goal>) -> Next {
    match goal {
        None => Next::Ignore,
        Some(_) => stay(Goal::Restart, &[]),
    }
}

fn clear_running(wish: Desired, goal: Option<&Goal>) -> Next {
    match (goal, wish) {
        (Some(Goal::Hold(_)), Desired::Running) => stay(Goal::Restart, &[]),
        (Some(Goal::Hold(_)), Desired::Paused) => stay(Goal::Pause, &[]),
        _ => Next::Ignore,
    }
}

fn probed(goal: Option<&Goal>) -> Next {
    match goal {
        None => to(State::Running, &[Effect::Save, Effect::OpenWorkers]),
        Some(_) => Next::Ignore,
    }
}

fn drained(goal: Option<&Goal>) -> Next {
    match goal {
        None => Next::Ignore,
        Some(Goal::Pause) => to(State::Paused, &save_and_tell()),
        Some(Goal::Hold(_)) => to(State::Held, &save_and_tell()),
        Some(Goal::Restart) => to(State::Queued, &save_and_tell()),
    }
}
