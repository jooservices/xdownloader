//! `xdl show`: everything the engine knows about one download.
use std::io::Write;

use clap::{Arg, Command};
use hyper::Method;

use super::downloads::encoded;
use super::table::print;
#[cfg(test)]
use super::{coverage::CommandInfo, table::Op};
use crate::client::{CliError, Client};

/// The parts of a download that can be asked for besides the download itself.
const PARTS: [&str; 7] = [
    "diagnosis",
    "gain",
    "connections",
    "segments",
    "speed-history",
    "log",
    "files",
];

/// `xdl show ID [--part PART]`
pub fn command() -> Command {
    Command::new("show")
        .about("Show one download, or one part of it")
        .arg(Arg::new("id").value_name("ID").required(true))
        .arg(
            Arg::new("part")
                .long("part")
                .value_name("PART")
                .value_parser(PARTS)
                .help("Show this part instead of the download itself"),
        )
}

/// The path of the download, or of its part.
fn path(id: &str, part: Option<&str>) -> String {
    let base = format!("/downloads/{}", encoded(id));
    part.map_or(base.clone(), |part| format!("{base}/{part}"))
}

/// Prints what the engine answers for the download.
///
/// # Errors
/// What the engine refused; see `CliError`.
pub async fn run(
    client: &Client,
    id: &str,
    part: Option<&str>,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let reply = client.send(Method::GET, &path(id, part), &[], None).await?;
    print(out, &reply.body);
    Ok(())
}

#[cfg(test)]
const DOWNLOAD: Op = ("GET", "/downloads/{id}");

/// The operations that `xdl show` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "show",
    operations: &[
        DOWNLOAD,
        ("GET", "/downloads/{id}/diagnosis"),
        ("GET", "/downloads/{id}/gain"),
        ("GET", "/downloads/{id}/connections"),
        ("GET", "/downloads/{id}/segments"),
        ("GET", "/downloads/{id}/speed-history"),
        ("GET", "/downloads/{id}/log"),
        ("GET", "/downloads/{id}/files"),
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_a_path_below_the_download() {
        assert_eq!(path("d 1", None), "/downloads/d%201");
        assert_eq!(path("d1", Some("log")), "/downloads/d1/log");
    }

    #[test]
    fn every_part_has_an_operation() {
        for part in PARTS {
            let want = format!("/downloads/{{id}}/{part}");
            assert!(
                INFO.operations.iter().any(|(_, path)| *path == want),
                "{part}"
            );
        }
        assert!(INFO.operations.contains(&DOWNLOAD));
    }
}
