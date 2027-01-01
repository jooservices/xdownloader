//! Shared parts of the XDWL-188 trials: scripts, PAC cases, the host DNS stub, the limits, the
//! watchdog and the one-line JSON report. Throwaway code.
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const LOOP_JS: &str = include_str!("../../scripts/loop.js");
pub const REGEX_JS: &str = include_str!("../../scripts/regex.js");
pub const MEMHOG_JS: &str = include_str!("../../scripts/memhog.js");
pub const RECURSION_JS: &str = include_str!("../../scripts/recursion.js");
pub const ESCAPE_JS: &str = include_str!("../../scripts/escape.js");
pub const DNSFLOOD_JS: &str = include_str!("../../scripts/dnsflood.js");
pub const PAC_JS: &str = include_str!("../../scripts/pac.js");
pub const PAC_HELPERS_JS: &str = include_str!("../../scripts/pac-helpers.js");

/// Limits given to an engine.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub timeout_ms: u64,
    pub mem_mb: u64,
    pub stack_kb: u64,
}

impl Limits {
    pub fn from_args(args: &[String]) -> Limits {
        Limits {
            timeout_ms: arg_u64(args, "--timeout-ms", 1000),
            mem_mb: arg_u64(args, "--mem-mb", 64),
            stack_kb: arg_u64(args, "--stack-kb", 512),
        }
    }
}

pub fn arg_u64(args: &[String], name: &str, default: u64) -> u64 {
    args.windows(2)
        .find(|w| w[0] == name)
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(default)
}

pub fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// For engines whose native function cannot return `null`: the host function `__dns` returns an empty
/// string for "not found"; this glue turns it into the `null` that PAC scripts test for.
pub const DNS_GLUE_JS: &str =
    "function dnsResolve(h) { var r = __dns(h); return r === '' ? null : r; }";

/// What a candidate must offer to the scenarios.
pub trait Js {
    /// Evaluates `src` and returns the completion value as a string, or the error text.
    fn eval(&mut self, src: &str) -> Result<String, String>;
    /// Runs pending promise jobs (for the dynamic import test).
    fn drain(&mut self);
}

static DNS_CALLS: AtomicU32 = AtomicU32::new(0);
/// Microseconds after `Report::started` at which the scenario script started (engine start-up is before it).
static RUN_STARTED_US: AtomicU64 = AtomicU64::new(0);
/// A host-provided DNS is a capability: the host answers from a fixed table and counts and caps
/// the calls. A real host would call the Lane of net-kit here, with its own time limit.
pub const DNS_BUDGET: u32 = 16;

pub fn dns_resolve(host: &str) -> Option<String> {
    if DNS_CALLS.fetch_add(1, Ordering::SeqCst) >= DNS_BUDGET {
        return None;
    }
    match host {
        "files.internal.example" => Some("172.20.1.5".into()),
        "db.example.com" => Some("10.1.2.3".into()),
        "download.example.net" => Some("203.0.113.7".into()),
        _ => host.parse::<std::net::Ipv4Addr>().ok().map(|ip| ip.to_string()),
    }
}

/// The budget is per call of FindProxyForURL.
pub fn reset_dns_budget() {
    DNS_CALLS.store(0, Ordering::SeqCst);
}

pub fn dns_calls() -> u32 {
    DNS_CALLS.load(Ordering::SeqCst)
}

pub fn my_ip_address() -> String {
    "198.51.100.23".into()
}

/// PAC cases: URL, host, expected result (`@default` depends on the day, see `expected`).
pub const PAC_CASES: &[(&str, &str, &str)] = &[
    ("http://intranet/", "intranet", "DIRECT"),
    ("http://printer.local/x", "printer.local", "DIRECT"),
    ("https://wiki.corp.example.com/a", "wiki.corp.example.com", "DIRECT"),
    ("http://10.9.8.7/x", "10.9.8.7", "DIRECT"),
    ("https://www.bank.example/login", "www.bank.example", "PROXY sec.example.com:3128"),
    ("https://secure.example.org/a", "secure.example.org", "PROXY sec.example.com:3128"),
    ("http://a.b.c.d.example.net/", "a.b.c.d.example.net", "SOCKS5 socks.example.com:1080"),
    ("ftp://ftp.example.net/f", "ftp.example.net", "PROXY ftp-gw.example.com:8080"),
    ("http://files.internal.example/x", "files.internal.example", "DIRECT"),
    ("https://download.example.net/f.iso", "download.example.net", "@default"),
    ("https://nx.invalid.example.net/", "nx.invalid.example.net", "@default"),
];

/// The PAC answer of the last rule depends on the day (weekdayRange SAT..SUN in GMT).
pub fn expected(raw: &str) -> String {
    if raw != "@default" {
        return raw.to_string();
    }
    let days = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86400);
    let weekday = (days + 4) % 7; // 0 = Sunday
    if weekday == 0 || weekday == 6 {
        "PROXY weekend.example.com:8080; DIRECT".into()
    } else {
        "PROXY proxy1.example.com:8080; PROXY proxy2.example.com:8080; DIRECT".into()
    }
}

/// Peak resident memory of this process in KiB, 0 when unknown.
pub fn peak_rss_kb() -> u64 {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("VmHWM:"))
                    .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
            })
            .unwrap_or(0)
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: getrusage fills the struct we pass; zeroed is a valid initial value.
        unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
                (usage.ru_maxrss as u64) / 1024 // macOS reports bytes
            } else {
                0
            }
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        // SAFETY: the struct is plain data; `cb` is set to its size as the API requires.
        unsafe {
            let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            if GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) != 0 {
                (c.PeakWorkingSetSize as u64) / 1024
            } else {
                0
            }
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        0
    }
}

pub struct Report {
    pub engine: String,
    pub scenario: String,
    started: Instant,
}

impl Report {
    pub fn new(engine: &str, scenario: &str) -> Report {
        Report { engine: engine.into(), scenario: scenario.into(), started: Instant::now() }
    }

    pub fn elapsed_ms(&self) -> u128 {
        self.started.elapsed().as_millis()
    }

    /// Prints the single JSON line of a run.
    pub fn print(&self, outcome: &str, detail: &str) {
        println!(
            "{{\"engine\":\"{}\",\"scenario\":\"{}\",\"outcome\":\"{}\",\"startup_ms\":{},\"run_ms\":{},\"peak_rss_kb\":{},\"detail\":\"{}\"}}",
            self.engine,
            self.scenario,
            outcome,
            RUN_STARTED_US.load(Ordering::SeqCst) / 1000,
            (self.started.elapsed().as_micros() as u64).saturating_sub(RUN_STARTED_US.load(Ordering::SeqCst)) / 1000,
            peak_rss_kb(),
            json_escape(detail)
        );
    }
}

pub fn json_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().take(6000) {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c if (c as u32) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Safety net of the trial itself (not a candidate feature): if the engine has not returned after
/// `hard_ms`, or the process passes `rss_cap_kb`, print the verdict and end the process.
pub fn start_watchdog(report: &Report, hard_ms: u64, rss_cap_kb: u64) {
    let engine = report.engine.clone();
    let scenario = report.scenario.clone();
    let started = report.started;
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(10));
        let r = Report { engine: engine.clone(), scenario: scenario.clone(), started };
        if peak_rss_kb() > rss_cap_kb {
            r.print("KILLED_BY_TRIAL_RSS_CAP", &format!("peak passed the trial cap of {rss_cap_kb} KiB"));
            std::process::exit(3);
        }
        if started.elapsed() > Duration::from_millis(hard_ms) {
            r.print("NOT_STOPPED", &format!("engine still running after {hard_ms} ms; trial ended the process"));
            std::process::exit(3);
        }
    });
}

/// Runs a scenario against a candidate.
pub fn run_scenario(js: &mut dyn Js, report: &Report, scenario: &str) {
    RUN_STARTED_US.store(report.started.elapsed().as_micros() as u64, Ordering::SeqCst);
    match scenario {
        "loop" => verdict(report, js.eval(LOOP_JS)),
        "regex" => verdict(report, js.eval(REGEX_JS)),
        "memhog" => verdict(report, js.eval(MEMHOG_JS)),
        "recursion" => verdict(report, js.eval(RECURSION_JS)),
        "escape" => escape(js, report),
        "pac" => pac(js, report),
        "bench" => bench(js, report),
        "dnsflood" => dnsflood(js, report),
        "idle" => report.print("IDLE", "engine created, nothing run"),
        other => report.print("BAD_SCENARIO", other),
    }
}

fn verdict(report: &Report, result: Result<String, String>) {
    match result {
        Ok(v) => report.print("RAN_TO_END", &v),
        Err(e) => report.print("STOPPED", &e),
    }
}

fn escape(js: &mut dyn Js, report: &Report) {
    let first = js.eval(ESCAPE_JS);
    js.drain();
    let late = js.eval("JSON.stringify(globalThis.__late === undefined ? null : globalThis.__late)");
    match (first, late) {
        (Ok(a), Ok(b)) => report.print("EVALUATED", &format!("{a} late={b}")),
        (a, b) => report.print("EVAL_ERROR", &format!("{a:?} {b:?}")),
    }
}

fn pac(js: &mut dyn Js, report: &Report) {
    if let Err(e) = js.eval(PAC_HELPERS_JS).and_then(|_| js.eval(PAC_JS)) {
        return report.print("LOAD_ERROR", &e);
    }
    let mut bad = Vec::new();
    for (url, host, raw) in PAC_CASES {
        let call = format!("FindProxyForURL('{url}', '{host}')");
        let want = expected(raw);
        reset_dns_budget();
        match js.eval(&call) {
            Ok(got) if got == want => {}
            other => bad.push(format!("{url} -> {other:?} (want {want})")),
        }
    }
    let detail = format!("cases={} wrong={} {}", PAC_CASES.len(), bad.len(), bad.join("; "));
    report.print(if bad.is_empty() { "PAC_OK" } else { "PAC_WRONG" }, &detail);
}

/// Cost of PAC evaluation: cold start is counted by the caller (`Report` starts before the engine is
/// built); here we time load of helpers + PAC and then 2000 calls that mix the PAC rules.
fn bench(js: &mut dyn Js, report: &Report) {
    let load = Instant::now();
    if let Err(e) = js.eval(PAC_HELPERS_JS).and_then(|_| js.eval(PAC_JS)) {
        return report.print("LOAD_ERROR", &e);
    }
    let load_us = load.elapsed().as_micros();
    let calls: Vec<String> = PAC_CASES
        .iter()
        .map(|(u, h, _)| format!("FindProxyForURL('{u}', '{h}')"))
        .collect();
    let rounds = 200; // 200 x 11 cases = 2200 calls
    let t = Instant::now();
    for _ in 0..rounds {
        for c in &calls {
            reset_dns_budget();
            if let Err(e) = js.eval(c) {
                return report.print("CALL_ERROR", &e);
            }
        }
    }
    let total = t.elapsed().as_micros();
    let n = (rounds * calls.len()) as u128;
    report.print("BENCH", &format!("load_us={load_us} calls={n} total_us={total} per_call_us={}", total / n));
}

fn dnsflood(js: &mut dyn Js, report: &Report) {
    reset_dns_budget();
    let result = js.eval(DNSFLOOD_JS);
    match result {
        Ok(v) => report.print("DNSFLOOD", &format!("script saw {v}; host counted {} calls, budget {DNS_BUDGET}", dns_calls())),
        Err(e) => report.print("DNSFLOOD_ERROR", &e),
    }
}
