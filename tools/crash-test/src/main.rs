//! Kills the engine without a warning at a random moment of a download, many times, and checks
//! the SHA-256 of the file: the promise "a file is never damaged".
//!
//! `crash-test --seed 1 --runs 200 --size 200MB --connections 1 --keep target/crash`
//!
//! Exit code: 0 when every file is right, 1 when a file is wrong or the engine does not finish
//! after the kill (the seed, the run and the logs are kept), 2 when the test could not be run.
mod args;
mod engine;
mod fail;
mod run;
mod source;

use std::cell::Cell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use args::Args;
use fail::{Failure, failed, show};
use run::Job;

const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;

/// The moment of the kill, counted from the add of the download: below `longest`, and the same
/// for the same seed and run, on every system.
pub fn kill_at(seed: u64, run: u32, longest: Duration) -> Duration {
    let mut z = seed.wrapping_add(u64::from(run).wrapping_mul(GOLDEN));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    let millis = u64::try_from(longest.as_millis()).unwrap_or(u64::MAX);
    Duration::from_millis(z % millis.max(1))
}

/// The engine program that stands beside this program.
fn default_engine() -> PathBuf {
    let this = std::env::current_exe().unwrap_or_default();
    this.with_file_name(format!("xdownloader{}", std::env::consts::EXE_SUFFIX))
}

/// The runs one after the other; the first that fails ends it.
fn runs(args: &Args, at: &Cell<u32>) -> Result<(), Failure> {
    let source = source::start(args.seed, args.size)
        .map_err(failed("cannot start the file server"))
        .map_err(Failure::Setup)?;
    let program = args.engine.clone().unwrap_or_else(default_engine);
    let job = Job {
        args,
        program,
        source: &source,
    };
    (1..=args.runs).try_for_each(|run| {
        at.set(run);
        run::one(&job, run)
    })
}

/// All runs; a failure comes with the number of its run, 0 when it is before the first.
fn all(args: &Args) -> Result<(), (u32, Failure)> {
    let at = Cell::new(0);
    runs(args, &at).map_err(|failure| (at.get(), failure))
}

fn report(args: &Args, result: Result<(), (u32, Failure)>) -> ExitCode {
    let Err((run, failure)) = result else {
        println!(
            "crash-test: seed {}: {} runs, every file is right",
            args.seed, args.runs
        );
        return ExitCode::SUCCESS;
    };
    let logs = show(&run::folder(&args.keep, run));
    eprintln!(
        "crash-test: FAILED seed {} run {run}: {}\nlogs kept in {logs}",
        args.seed,
        failure.text()
    );
    ExitCode::from(failure.code())
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    match args::parse(&words) {
        Ok(args) => report(&args, all(&args)),
        Err(text) => {
            eprintln!("{text}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(2);

    #[test]
    fn kill_at_is_the_same_for_the_same_seed_and_run() {
        assert_eq!(kill_at(1, 1, LONG), kill_at(1, 1, LONG));
        assert_eq!(kill_at(u64::MAX, 7, LONG), kill_at(u64::MAX, 7, LONG));
    }

    #[test]
    fn kill_at_differs_between_seeds_and_between_runs() {
        assert_ne!(kill_at(1, 1, LONG), kill_at(2, 1, LONG));
        let moments: std::collections::BTreeSet<_> =
            (1..=50).map(|run| kill_at(1, run, LONG)).collect();
        assert!(moments.len() > 40, "{}", moments.len());
    }

    #[test]
    fn kill_at_stays_below_the_longest_moment() {
        for run in 1..=500 {
            assert!(kill_at(9, run, LONG) < LONG);
            assert!(kill_at(9, run, Duration::from_millis(3)) < Duration::from_millis(3));
        }
    }

    #[test]
    fn kill_at_is_zero_when_there_is_no_time() {
        assert_eq!(kill_at(1, 1, Duration::ZERO), Duration::ZERO);
        assert!(kill_at(1, 1, Duration::MAX) < Duration::MAX);
    }

    #[test]
    fn the_default_engine_stands_beside_this_program() {
        let name = default_engine();
        let expected = format!("xdownloader{}", std::env::consts::EXE_SUFFIX);
        assert_eq!(name.file_name().unwrap().to_string_lossy(), expected);
    }
}
