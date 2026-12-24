//! The commands: each one sends requests to the Downloads API and prints the answer.
use std::future::Future;
use std::io::Write;
use std::path::Path;
use std::pin::{Pin, pin};
use std::time::Duration;

use clap::ArgMatches;
use hyper::Method;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client::{CliError, Client, new_idempotency_key, shown, unknown};

/// How often `--wait` asks the engine.
const POLL: Duration = Duration::from_millis(200);

/// What the user asked for.
#[derive(Debug, PartialEq, Eq)]
pub enum Job {
    /// `xdl add <link> [--to DIR] [--connections N] [--wait]`
    Add {
        link: String,
        to: Option<String>,
        connections: Option<u16>,
        wait: bool,
    },
    /// `xdl list [--json]`
    List { json: bool },
    /// `xdl pause <id>`
    Pause(String),
    /// `xdl resume <id>`
    Resume(String),
    /// `xdl remove <id> [--files=trash|delete]`
    Remove { id: String, files: Option<String> },
}

impl Job {
    /// The job that the words of the command `name` ask for; clap has checked them.
    pub fn read(name: &str, words: &ArgMatches) -> Self {
        let text = |key: &str| words.get_one::<String>(key).cloned();
        let id = || text("id").expect("the id is required");
        match name {
            "add" => Self::Add {
                link: text("link").expect("the link is required"),
                to: text("to"),
                connections: words.get_one::<u16>("connections").copied(),
                wait: words.get_flag("wait"),
            },
            "list" => Self::List {
                json: words.get_flag("json"),
            },
            "pause" => Self::Pause(id()),
            "resume" => Self::Resume(id()),
            _ => Self::Remove {
                id: id(),
                files: text("files"),
            },
        }
    }
}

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
}

fn encoded(text: &str) -> String {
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
async fn target(client: &Client, dir: &str) -> Result<Value, CliError> {
    let wrong = || CliError::Usage(format!("--to {dir} is not inside an allowed folder"));
    let roots: Vec<Root> = client
        .send(Method::GET, "/storage/roots", &[], None)
        .await?
        .read()?;
    let wanted = std::path::absolute(dir).map_err(|_| wrong())?;
    let (root, folder) = locate(&roots, &wanted).ok_or_else(wrong)?;
    Ok(json!({"root": root, "folder": folder, "name": null}))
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

async fn add(
    client: &Client,
    (link, to, connections, wait): (String, Option<String>, Option<u16>, bool),
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<(), CliError> {
    let mut body = json!({"url": link, "desired_state": "running"});
    if let Some(dir) = to {
        body["target"] = target(client, &dir).await?;
    }
    if let Some(count) = connections {
        body["plan"] = json!({"connections": count});
    }
    let key = [("Idempotency-Key", new_idempotency_key())];
    let item: Item = client
        .send(Method::POST, "/downloads", &key, Some(&body))
        .await?
        .read()?;
    let _ = writeln!(out, "{}", item.id);
    if wait {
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
async fn list(client: &Client, json: bool, out: &mut dyn Write) -> Result<(), CliError> {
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

async fn change(client: &Client, id: &str, wish: &str) -> Result<(), CliError> {
    let path = format!("/downloads/{}", encoded(id));
    let body = json!({"desired_state": wish});
    client.send(Method::PATCH, &path, &[], Some(&body)).await?;
    Ok(())
}

/// `DELETE` needs the revision that was read last, so it is read first.
async fn remove(client: &Client, id: &str, files: Option<String>) -> Result<(), CliError> {
    let path = format!("/downloads/{}", encoded(id));
    let read = client.send(Method::GET, &path, &[], None).await?;
    let held: Vec<_> = read.etag.into_iter().map(|tag| ("If-Match", tag)).collect();
    let query = files.map_or_else(String::new, |kind| format!("?files={kind}"));
    client
        .send(Method::DELETE, &format!("{path}{query}"), &held, None)
        .await?;
    Ok(())
}

/// Runs the command; what it prints goes to `out` (answers) and `err` (progress).
///
/// # Errors
/// What the engine refused or what went wrong on the way; see `CliError`.
pub async fn run(
    client: &Client,
    job: Job,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<(), CliError> {
    match job {
        Job::Add {
            link,
            to,
            connections,
            wait,
        } => add(client, (link, to, connections, wait), out, err).await,
        Job::List { json } => list(client, json, out).await,
        Job::Pause(id) => change(client, &id, "paused").await,
        Job::Resume(id) => change(client, &id, "running").await,
        Job::Remove { id, files } => remove(client, &id, files).await,
    }
}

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
