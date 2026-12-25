//! The words of XDWL-129: add, list, pause, resume and remove.
use std::future::Future;
use std::io::Write;
use std::path::Path;
use std::pin::{Pin, pin};
use std::time::Duration;

use hyper::Method;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::{Value, json};

#[cfg(test)]
use super::coverage::CommandInfo;
use crate::client::{CliError, Client, new_idempotency_key, shown, unknown};

/// How often `--wait` asks the engine.
const POLL: Duration = Duration::from_millis(200);

#[derive(Deserialize)]
struct Failure {
    code: String,
}

#[derive(Deserialize)]
struct Item {
    id: String,
    name: String,
    state: String,
    done: u64,
    size: Option<u64>,
    failure: Option<Failure>,
}

/// One page of the list, with the downloads as the engine wrote them.
#[derive(Deserialize)]
struct Page {
    items: Vec<Value>,
    next: Option<String>,
}

#[derive(Deserialize)]
struct Root {
    id: String,
    path: String,
    default: bool,
}

pub(super) struct Options {
    pub(super) link: String,
    pub(super) to: Option<String>,
    pub(super) name: Option<String>,
    pub(super) connections: Option<u16>,
    pub(super) no_questions: bool,
    pub(super) paused: bool,
    pub(super) when_done: Option<String>,
    pub(super) wait: bool,
}

pub(super) fn encoded(text: &str) -> String {
    utf8_percent_encode(text, NON_ALPHANUMERIC).to_string()
}

/// How far a download is: `42%`, or the bytes when the size is not known.
fn progress(item: &Item) -> String {
    match item.size.filter(|size| *size > 0) {
        Some(size) => format!("{:>3}%", u128::from(item.done) * 100 / u128::from(size)),
        None => format!("{} B", item.done),
    }
}

/// The root that holds `wanted` (the longest one when several do) and the folder inside it.
fn locate(roots: &[Root], wanted: &Path) -> Option<(String, String)> {
    roots
        .iter()
        .filter_map(|root| {
            let inside = wanted.strip_prefix(&root.path).ok()?;
            Some((root.path.len(), root.id.clone(), shown(inside)))
        })
        .max_by_key(|found| found.0)
        .map(|(_, id, folder)| (id, folder))
}

/// `--to DIR` as a `Target`: the allowed folder that holds it, else a usage error.
async fn target(client: &Client, dir: Option<&str>, name: Option<&str>) -> Result<Value, CliError> {
    let wrong = || {
        dir.map_or_else(
            || CliError::Usage("--name has no default allowed folder".into()),
            |dir| CliError::Usage(format!("--to {dir} is not inside an allowed folder")),
        )
    };
    let roots: Vec<Root> = client
        .send(Method::GET, "/storage/roots", &[], None)
        .await?
        .read()?;
    let (root, folder) = match dir {
        Some(dir) => {
            let wanted = std::path::absolute(dir).map_err(|_| wrong())?;
            locate(&roots, &wanted).ok_or_else(wrong)?
        }
        None => (
            roots
                .iter()
                .find(|root| root.default)
                .map(|root| root.id.clone())
                .ok_or_else(wrong)?,
            String::new(),
        ),
    };
    Ok(json!({"root": root, "folder": folder, "name": name}))
}

/// Writes the line of a download that is waited for over the line before it.
fn show_progress(err: &mut dyn Write, item: &Item) {
    let _ = write!(err, "\r{} {}", progress(item), item.name);
    let _ = err.flush();
}

/// Sleeps for `time`, or ends with `Interrupted` when Ctrl-C comes first. The signal handler is
/// installed the first time `stop` is polled, so a zero `time` installs it without waiting.
async fn pause<S>(stop: &mut Pin<&mut S>, time: Duration) -> Result<(), CliError>
where
    S: Future<Output = std::io::Result<()>>,
{
    tokio::select! {
        biased;
        _ = stop.as_mut() => Err(CliError::Interrupted),
        () = tokio::time::sleep(time) => Ok(()),
    }
}

/// Waits until the download is complete (`Ok`) or failed, showing one line on stderr.
async fn follow(client: &Client, id: &str, err: &mut dyn Write) -> Result<(), CliError> {
    let path = format!("/downloads/{}", encoded(id));
    // Ctrl-C is caught from here on, before the first line is shown: a signal sent once that line
    // is on screen must end the wait, not the process.
    let mut stop = pin!(tokio::signal::ctrl_c());
    pause(&mut stop, Duration::ZERO).await?;
    loop {
        let reply = client.send(Method::GET, &path, &[], None).await?;
        let item: Item = reply.read()?;
        show_progress(err, &item);
        match item.state.as_str() {
            "completed" => {
                let _ = writeln!(err);
                return Ok(());
            }
            "failed" => {
                let _ = writeln!(err);
                let code = item
                    .failure
                    .map_or_else(|| "download.failed".to_owned(), |f| f.code);
                return Err(CliError::Api {
                    status: reply.status,
                    code,
                });
            }
            _ => {}
        }
        if let Err(stopped) = pause(&mut stop, POLL).await {
            let _ = writeln!(err);
            return Err(stopped);
        }
    }
}

pub(super) async fn add(
    client: &Client,
    options: Options,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<(), CliError> {
    let mut body = json!({
        "url": options.link,
        "desired_state": if options.paused { "paused" } else { "running" }
    });
    if options.to.is_some() || options.name.is_some() {
        body["target"] = target(client, options.to.as_deref(), options.name.as_deref()).await?;
    }
    if let Some(count) = options.connections {
        body["plan"] = json!({"connections": count});
    }
    if options.no_questions {
        body["on_duplicate"] = json!("skip");
    }
    if let Some(when_done) = options.when_done {
        body["extras"] = json!({"when_done": when_done});
    }
    let key = [("Idempotency-Key", new_idempotency_key())];
    let item: Item = client
        .send(Method::POST, "/downloads", &key, Some(&body))
        .await?
        .read()?;
    let _ = writeln!(out, "{}", item.id);
    if options.wait {
        return follow(client, &item.id, err).await;
    }
    Ok(())
}

/// Every page of the list.
async fn everything(client: &Client) -> Result<Vec<Value>, CliError> {
    let mut path = "/downloads?limit=100".to_owned();
    let mut all = Vec::new();
    loop {
        let page: Page = client.send(Method::GET, &path, &[], None).await?.read()?;
        all.extend(page.items);
        let Some(next) = page.next else {
            return Ok(all);
        };
        path = format!("/downloads?limit=100&cursor={}", encoded(&next));
    }
}

/// One line for each download, or with `--json` one document like a page of the API.
pub(super) async fn list(client: &Client, json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    let all = everything(client).await?;
    if json {
        let page = json!({"items": all, "next": null, "total": all.len()});
        let _ = writeln!(out, "{page}");
        return Ok(());
    }
    for value in all {
        let item: Item = serde_json::from_value(value).map_err(|_| unknown(200))?;
        let _ = writeln!(
            out,
            "{}\t{}\t{}\t{}",
            item.id,
            item.state,
            progress(&item),
            item.name
        );
    }
    Ok(())
}

pub(super) async fn change(client: &Client, id: &str, wish: &str) -> Result<(), CliError> {
    let path = format!("/downloads/{}", encoded(id));
    let body = json!({"desired_state": wish});
    client.send(Method::PATCH, &path, &[], Some(&body)).await?;
    Ok(())
}

/// `DELETE` needs the revision that was read last, so it is read first.
pub(super) async fn remove(
    client: &Client,
    id: &str,
    files: Option<String>,
) -> Result<(), CliError> {
    let path = format!("/downloads/{}", encoded(id));
    let read = client.send(Method::GET, &path, &[], None).await?;
    let held: Vec<_> = read.etag.into_iter().map(|tag| ("If-Match", tag)).collect();
    let query = files.map_or_else(String::new, |kind| format!("?files={kind}"));
    client
        .send(Method::DELETE, &format!("{path}{query}"), &held, None)
        .await?;
    Ok(())
}

/// The operations that the words of XDWL-129 call.
#[cfg(test)]
pub const INFOS: [CommandInfo; 5] = [
    CommandInfo {
        name: "add",
        operations: &[("POST", "/downloads")],
    },
    CommandInfo {
        name: "list",
        operations: &[("GET", "/downloads")],
    },
    CommandInfo {
        name: "pause",
        operations: &[("PATCH", "/downloads/{id}")],
    },
    CommandInfo {
        name: "resume",
        operations: &[("PATCH", "/downloads/{id}")],
    },
    CommandInfo {
        name: "remove",
        operations: &[("DELETE", "/downloads/{id}")],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn item(done: u64, size: Option<u64>) -> Item {
        Item {
            id: "d1".into(),
            name: "a.bin".into(),
            state: "running".into(),
            done,
            size,
            failure: None,
        }
    }

    fn root(id: &str, path: &str) -> Root {
        Root {
            id: id.into(),
            path: path.into(),
            default: false,
        }
    }

    #[test]
    fn progress_is_a_percent_or_the_bytes() {
        assert_eq!(progress(&item(5, Some(10))), " 50%");
        assert_eq!(progress(&item(10, Some(10))), "100%");
        assert_eq!(progress(&item(u64::MAX, Some(u64::MAX))), "100%");
        assert_eq!(progress(&item(7, None)), "7 B");
        assert_eq!(progress(&item(7, Some(0))), "7 B");
    }

    #[test]
    fn the_longest_root_that_holds_the_folder_is_chosen() {
        let roots = [
            root("a", "/data"),
            root("b", "/data/films"),
            root("c", "/other"),
        ];
        let found = locate(&roots, Path::new("/data/films/new/year"));
        assert_eq!(found, Some(("b".to_owned(), "new/year".to_owned())));
        let top = locate(&roots, Path::new("/data/music"));
        assert_eq!(top, Some(("a".to_owned(), "music".to_owned())));
        assert_eq!(
            locate(&roots, Path::new("/data")),
            Some(("a".to_owned(), String::new()))
        );
        assert_eq!(locate(&roots, Path::new("/database")), None);
        assert_eq!(locate(&[], Path::new("/data")), None);
    }

    #[test]
    fn ids_and_cursors_are_made_safe_for_a_path() {
        assert_eq!(encoded("a/b c?"), "a%2Fb%20c%3F");
    }
}
