//! Names what slows a download most, from the time its workers waited.
use serde::Serialize;
use std::time::Duration;

/// Samples needed before a verdict (one every 3 seconds, so 15 seconds).
const NEEDED: usize = 5;
const CAUSES: usize = 5;

/// How long all workers of one download waited in one sample, by cause.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Waits {
    /// From the request to the first byte, and reading while the speed per connection is steady and the line is not full.
    pub server: Duration,
    /// Reading while the line is full.
    pub network: Duration,
    /// Inside `write_at` and sync.
    pub disk: Duration,
    /// From ready to running.
    pub cpu: Duration,
    /// Inside `Budget::take`.
    pub limit: Duration,
}

impl Waits {
    fn by_cause(&self) -> [u128; CAUSES] {
        [self.server, self.network, self.disk, self.cpu, self.limit].map(|d| d.as_nanos())
    }
}

/// What holds a download back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Bottleneck {
    /// The server answers or sends slowly.
    Server,
    /// The line is full.
    Network,
    /// The disk writes slowly.
    Disk,
    /// The machine has no time to run the workers.
    Cpu,
    /// The speed limit of the user.
    Limit,
    /// Not enough measurements yet.
    Unknown,
}

const ORDER: [Bottleneck; CAUSES] = [
    Bottleneck::Server,
    Bottleneck::Network,
    Bottleneck::Disk,
    Bottleneck::Cpu,
    Bottleneck::Limit,
];

/// Share of the time of a worker for each cause; the five add up to 100, or are all 0 without any wait.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Percent {
    /// Share of the server.
    pub server: u64,
    /// Share of the network.
    pub network: u64,
    /// Share of the disk.
    pub disk: u64,
    /// Share of the CPU.
    pub cpu: u64,
    /// Share of the limit.
    pub limit: u64,
}

/// The answer of `GET /downloads/{id}/diagnosis`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Diagnosis {
    /// The largest cause, or `unknown`.
    pub bottleneck: Bottleneck,
    /// Share of each cause.
    pub percent: Percent,
    /// Present speed of one connection.
    pub per_connection_bytes_per_sec: u64,
    /// Line minus present speed; 0 when the line is not known.
    pub spare_bytes_per_sec: u64,
    /// Spare as a share of the line.
    pub spare_percent: u64,
    /// How many samples exist.
    pub samples: u64,
}

/// Names the bottleneck from the samples (the last 5 count). `now` is the moment of the call in
/// seconds; the verdict does not depend on it, because every sample already is a span of time.
pub fn diagnose(waits: &[Waits], per_connection: u64, line: Option<u64>, _now: u64) -> Diagnosis {
    let (spare, spare_percent) = spare(per_connection, line);
    let mut diagnosis = Diagnosis {
        bottleneck: Bottleneck::Unknown,
        percent: Percent::default(),
        per_connection_bytes_per_sec: per_connection,
        spare_bytes_per_sec: spare,
        spare_percent,
        samples: waits.len() as u64,
    };
    if waits.len() >= NEEDED {
        let totals = totals(&waits[waits.len() - NEEDED..]);
        if let Some(largest) = largest(&totals) {
            diagnosis.bottleneck = ORDER[largest];
            diagnosis.percent = percent(&totals);
        }
    }
    diagnosis
}

fn totals(recent: &[Waits]) -> [u128; CAUSES] {
    let mut sum = [0u128; CAUSES];
    for each in recent {
        for (total, wait) in sum.iter_mut().zip(each.by_cause()) {
            *total += wait;
        }
    }
    sum
}

/// Index of the largest total; the first one wins a tie; `None` when nobody waited.
fn largest(totals: &[u128; CAUSES]) -> Option<usize> {
    let best = (1..CAUSES).fold(0, |best, i| if totals[i] > totals[best] { i } else { best });
    (totals[best] > 0).then_some(best)
}

/// Whole percents that add up to 100: the rest after rounding down goes to the largest remainders.
fn percent(totals: &[u128; CAUSES]) -> Percent {
    let all: u128 = totals.iter().sum();
    let mut shares = totals.map(|t| (t * 100 / all) as u64);
    let mut order: Vec<usize> = (0..CAUSES).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(totals[i] * 100 % all));
    let missing = 100 - shares.iter().sum::<u64>();
    for &i in order.iter().take(missing as usize) {
        shares[i] += 1;
    }
    let [server, network, disk, cpu, limit] = shares;
    Percent {
        server,
        network,
        disk,
        cpu,
        limit,
    }
}

fn spare(per_connection: u64, line: Option<u64>) -> (u64, u64) {
    let line = line.unwrap_or(0);
    let spare = line.saturating_sub(per_connection);
    let percent = if line == 0 {
        0
    } else {
        (u128::from(spare) * 100 / u128::from(line)) as u64
    };
    (spare, percent)
}
