//! `xdl open`: open the file of a download, or its folder, on the computer of the engine.
use clap::{Arg, ArgAction, Command};
use hyper::Method;
use serde_json::json;

use super::downloads::encoded;
#[cfg(test)]
use super::{coverage::CommandInfo, table::Op};
use crate::client::{CliError, Client};

/// `xdl open ID [--folder] [--accept-risk]`
pub fn command() -> Command {
    Command::new("open")
        .about("Open the file of a download, or its folder, on the computer of the engine")
        .arg(Arg::new("id").value_name("ID").required(true))
        .arg(
            Arg::new("folder")
                .long("folder")
                .action(ArgAction::SetTrue)
                .help("Open the folder instead of the file"),
        )
        .arg(
            Arg::new("accept_risk")
                .long("accept-risk")
                .action(ArgAction::SetTrue)
                .help("Open a file although the engine warned about it"),
        )
}

/// The body of the request.
fn body(folder: bool, accept_risk: bool) -> serde_json::Value {
    let what = if folder { "folder" } else { "file" };
    json!({"what": what, "accept_risk": accept_risk})
}

/// Asks the engine to open the file or the folder.
///
/// # Errors
/// What the engine refused; see `CliError`.
pub async fn run(
    client: &Client,
    id: &str,
    (folder, accept_risk): (bool, bool),
) -> Result<(), CliError> {
    let path = format!("/downloads/{}/openings", encoded(id));
    let body = body(folder, accept_risk);
    client.send(Method::POST, &path, &[], Some(&body)).await?;
    Ok(())
}

#[cfg(test)]
const OPENINGS: Op = ("POST", "/downloads/{id}/openings");

/// The operations that `xdl open` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "open",
    operations: &[OPENINGS],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_names_the_file_or_the_folder() {
        assert_eq!(
            body(false, false),
            json!({"what": "file", "accept_risk": false})
        );
        assert_eq!(
            body(true, true),
            json!({"what": "folder", "accept_risk": true})
        );
    }
}
