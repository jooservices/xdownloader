//! The host program without any engine: the size reference for the three candidates.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let scenario = args.get(1).map_or("idle", String::as_str);
    let report = trial_common::Report::new("baseline", scenario);
    report.print("NO_ENGINE", "");
}
