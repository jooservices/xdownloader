//! The words after `crash-test`.
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

/// What the user asked for.
#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    /// `--seed N`: every kill moment comes from it.
    pub seed: u64,
    /// `--runs N`: how many times the engine is killed.
    pub runs: u32,
    /// `--size 200MB`: the size of the file in bytes.
    pub size: u64,
    /// `--connections N`: connections per file.
    pub connections: u32,
    /// `--keep DIR`: the folder of the runs; a run that fails stays in it.
    pub keep: PathBuf,
    /// `--engine PROGRAM`: the engine program; by default the one beside this program.
    pub engine: Option<PathBuf>,
    /// `--longest MILLISECONDS`: the kill moment is below this.
    pub longest: Duration,
    /// `--wait SECONDS`: how long the engine has after the restart to finish the file.
    pub wait: Duration,
}

pub const USAGE: &str = "usage: crash-test [--seed N] [--runs N] [--size 200MB] [--connections N] \
[--keep DIR] [--engine PROGRAM] [--longest MILLISECONDS] [--wait SECONDS]";

/// Units of a size: decimal, as everywhere in the product (KB = 1,000 bytes).
const UNITS: [(&str, u64); 5] = [
    ("", 1),
    ("B", 1),
    ("KB", 1_000),
    ("MB", 1_000_000),
    ("GB", 1_000_000_000),
];

impl Args {
    fn start() -> Self {
        Self {
            seed: 1,
            runs: 200,
            size: 200_000_000,
            connections: 1,
            keep: PathBuf::from("target/crash"),
            engine: None,
            longest: Duration::from_millis(2000),
            wait: Duration::from_secs(180),
        }
    }

    fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        match name {
            "--seed" => self.seed = number(name, value)?,
            "--runs" => self.runs = number(name, value)?,
            "--size" => self.size = size(value)?,
            "--connections" => self.connections = number(name, value)?,
            "--keep" => self.keep = PathBuf::from(value),
            "--engine" => self.engine = Some(PathBuf::from(value)),
            "--longest" => self.longest = Duration::from_millis(number(name, value)?),
            "--wait" => self.wait = Duration::from_secs(number(name, value)?),
            other => return Err(format!("unknown word {other}\n{USAGE}")),
        }
        Ok(())
    }
}

/// Reads the words; the error is the text to print.
pub fn parse(words: &[String]) -> Result<Args, String> {
    let mut args = Args::start();
    for pair in words.chunks(2) {
        let [name, value] = pair else {
            return Err(format!("{} needs a value\n{USAGE}", pair[0]));
        };
        args.set(name, value)?;
    }
    Ok(args)
}

fn number<T: FromStr>(name: &str, value: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("{name} needs a number, not {value}\n{USAGE}"))
}

/// `200MB`, `64KB`, `5000`: a number and an optional unit.
fn size(value: &str) -> Result<u64, String> {
    let at = value
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(value.len());
    let (digits, unit) = value.split_at(at);
    let unit = unit.to_ascii_uppercase();
    let times = UNITS
        .iter()
        .find(|(name, _)| *name == unit)
        .map(|(_, times)| *times);
    digits
        .parse::<u64>()
        .ok()
        .zip(times)
        .and_then(|(count, times)| count.checked_mul(times))
        .filter(|bytes| *bytes > 0)
        .ok_or_else(|| format!("--size needs a size like 200MB, not {value}\n{USAGE}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|w| (*w).to_owned()).collect()
    }

    #[test]
    fn it_has_the_values_of_the_ticket_without_words() {
        let args = parse(&[]).unwrap();
        assert_eq!((args.seed, args.runs, args.size), (1, 200, 200_000_000));
        assert_eq!(args.connections, 1);
        assert_eq!(args.keep, PathBuf::from("target/crash"));
        assert_eq!(args.engine, None);
    }

    #[test]
    fn it_reads_every_word() {
        let list = [
            "--seed",
            "7",
            "--runs",
            "3",
            "--size",
            "5kb",
            "--connections",
            "4",
            "--keep",
            "k",
            "--engine",
            "e",
            "--longest",
            "50",
            "--wait",
            "9",
        ];
        let args = parse(&words(&list)).unwrap();
        assert_eq!(
            (args.seed, args.runs, args.size, args.connections),
            (7, 3, 5000, 4)
        );
        assert_eq!(args.keep, PathBuf::from("k"));
        assert_eq!(args.engine, Some(PathBuf::from("e")));
        assert_eq!(args.longest, Duration::from_millis(50));
        assert_eq!(args.wait, Duration::from_secs(9));
    }

    #[test]
    fn it_reads_sizes_with_and_without_a_unit() {
        assert_eq!(size("200MB"), Ok(200_000_000));
        assert_eq!(size("2GB"), Ok(2_000_000_000));
        assert_eq!(size("12"), Ok(12));
        assert_eq!(size("12B"), Ok(12));
    }

    #[test]
    fn it_refuses_wrong_sizes() {
        for bad in ["", "MB", "0", "1XB", "-1", "99999999999GB", "1.5MB"] {
            assert!(size(bad).unwrap_err().contains("--size needs"), "{bad}");
        }
    }

    #[test]
    fn it_refuses_wrong_words() {
        assert!(
            parse(&words(&["--what", "1"]))
                .unwrap_err()
                .contains("unknown word --what")
        );
        assert!(
            parse(&words(&["--seed"]))
                .unwrap_err()
                .contains("--seed needs a value")
        );
        assert!(
            parse(&words(&["--seed", "x"]))
                .unwrap_err()
                .contains("needs a number, not x")
        );
    }
}
