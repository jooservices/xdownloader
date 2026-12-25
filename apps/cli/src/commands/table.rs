//! Commands that are one request each, written as data: a noun has verbs, a verb is one operation.
use std::io::Write;

use clap::{Arg, ArgAction, ArgMatches, Command};
use hyper::Method;
use serde_json::{Map, Value};

use super::downloads::encoded;
use crate::client::{CliError, Client};

/// An operation of the API: the method and the path below `/api/v1`.
pub type Op = (&'static str, &'static str);

/// One operation of the API as a word: `xdl queue change ID`.
#[derive(Debug, PartialEq, Eq)]
pub struct Verb {
    pub name: &'static str,
    pub about: &'static str,
    pub method: &'static str,
    /// The path below `/api/v1`; `{id}` or `{name}` is the one word that the user types.
    pub path: &'static str,
    /// The engine wants `If-Match`: the user gives it with `--if-match`.
    pub guarded: bool,
    /// For a guarded verb that is not given `--if-match`: the path to read the revision from.
    pub read: Option<&'static str>,
}

/// A word with its verbs, such as `queue`.
#[derive(Debug, PartialEq, Eq)]
pub struct Noun {
    pub name: &'static str,
    pub about: &'static str,
    pub verbs: &'static [Verb],
}

/// A verb without a revision and without a path to read it from. A macro, so that the nouns are
/// plain constants.
macro_rules! verb {
    ($name:expr, $about:expr, $op:expr $(,)?) => {
        $crate::commands::table::Verb {
            name: $name,
            about: $about,
            method: $op.0,
            path: $op.1,
            guarded: false,
            read: None,
        }
    };
}

/// A verb for which the engine wants the revision that was read last; `$read` is where to read it.
macro_rules! guarded {
    ($name:expr, $about:expr, $op:expr, $read:expr $(,)?) => {
        $crate::commands::table::Verb {
            name: $name,
            about: $about,
            method: $op.0,
            path: $op.1,
            guarded: true,
            read: $read,
        }
    };
}

pub(super) use {guarded, verb};

/// What the user typed after the verb.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Words {
    pub id: Option<String>,
    pub query: Vec<String>,
    pub set: Vec<String>,
    pub json: Option<String>,
    pub if_match: Option<String>,
}

fn has_body(method: &str) -> bool {
    matches!(method, "POST" | "PUT" | "PATCH")
}

/// The name of the word in the path: `NAME` for `{name}`, `ID` for any other.
fn holder(path: &str) -> Option<&'static str> {
    if path.contains("{name}") {
        return Some("NAME");
    }
    path.contains('{').then_some("ID")
}

fn many(id: &'static str, name: &'static str, long: &'static str, help: &'static str) -> Arg {
    Arg::new(id)
        .long(long)
        .value_name(name)
        .action(ArgAction::Append)
        .help(help)
}

fn verb_command(verb: &Verb) -> Command {
    let mut command = Command::new(verb.name).about(verb.about);
    if let Some(name) = holder(verb.path) {
        command = command.arg(Arg::new("id").value_name(name).required(true));
    }
    command = command.arg(many(
        "query",
        "KEY=VALUE",
        "query",
        "A parameter of the request; repeat it for more",
    ));
    if has_body(verb.method) {
        command = command
            .arg(many(
                "set",
                "KEY=VALUE",
                "set",
                "A field of the request; the value is JSON when it is, else text",
            ))
            .arg(
                Arg::new("json")
                    .long("json")
                    .value_name("JSON")
                    .help("The whole request as JSON"),
            );
    }
    if verb.guarded {
        command = command.arg(
            Arg::new("if_match")
                .long("if-match")
                .value_name("REVISION")
                .help("The revision that was read last; read for you when the engine can tell it"),
        );
    }
    command
}

/// The command of a noun with one subcommand for each verb.
pub fn noun_command(noun: &'static Noun) -> Command {
    Command::new(noun.name)
        .about(noun.about)
        .subcommand_required(true)
        .subcommands(noun.verbs.iter().map(verb_command))
}

/// The words that clap has checked, for the verb `verb` of its noun.
pub fn read(words: &ArgMatches) -> Words {
    let text = |key: &str| words.try_get_one::<String>(key).ok().flatten().cloned();
    let list = |key: &str| {
        let found = words.try_get_many::<String>(key).ok().flatten();
        found.map_or_else(Vec::new, |each| each.cloned().collect())
    };
    Words {
        id: text("id"),
        query: list("query"),
        set: list("set"),
        json: text("json"),
        if_match: text("if_match"),
    }
}

fn usage(text: &str) -> CliError {
    CliError::Usage(text.to_owned())
}

/// `KEY=VALUE` as the two parts.
fn pair(text: &str) -> Result<(&str, &str), CliError> {
    text.split_once('=')
        .ok_or_else(|| CliError::Usage(format!("{text} is not KEY=VALUE")))
}

/// The path with the word of the user in it, and `?` and the query behind it.
fn address(template: &str, id: Option<&str>, query: &[String]) -> Result<String, CliError> {
    let mut path = match (template.find('{'), template.find('}'), id) {
        (Some(from), Some(to), Some(id)) => {
            format!(
                "{}{}{}",
                &template[..from],
                encoded(id),
                &template[to + 1..]
            )
        }
        _ => template.to_owned(),
    };
    for (number, text) in query.iter().enumerate() {
        let (key, value) = pair(text)?;
        path.push(if number == 0 { '?' } else { '&' });
        path.push_str(&format!("{}={}", encoded(key), encoded(value)));
    }
    Ok(path)
}

/// A value that is JSON stays JSON (`5`, `true`, `[1]`), anything else is text.
fn value(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

/// The body of the request: `--json` first, then every `--set` over it.
fn body(json: Option<&str>, set: &[String]) -> Result<Value, CliError> {
    let mut whole = match json {
        Some(text) => serde_json::from_str(text).map_err(|_| usage("--json is not JSON"))?,
        None => Value::Object(Map::new()),
    };
    for text in set {
        let (key, text) = pair(text)?;
        let fields = whole
            .as_object_mut()
            .ok_or_else(|| usage("--set needs --json to be an object"))?;
        fields.insert(key.to_owned(), value(text));
    }
    Ok(whole)
}

/// The revision for `If-Match`: the one that was given, else the one the engine reads out.
async fn revision(
    client: &Client,
    verb: &Verb,
    words: &Words,
) -> Result<Vec<(&'static str, String)>, CliError> {
    if !verb.guarded {
        return Ok(Vec::new());
    }
    let tag = match (&words.if_match, verb.read) {
        (Some(given), _) => Some(given.clone()),
        (None, Some(read)) => {
            let path = address(read, words.id.as_deref(), &[])?;
            client.send(Method::GET, &path, &[], None).await?.etag
        }
        (None, None) => None,
    };
    Ok(tag.into_iter().map(|tag| ("If-Match", tag)).collect())
}

/// Writes the answer as one line of JSON; no answer writes nothing.
pub fn print(out: &mut dyn Write, answer: &Value) {
    if !answer.is_null() {
        let _ = writeln!(out, "{answer}");
    }
}

/// Sends the request of the verb and prints what the engine answers.
///
/// # Errors
/// A usage error for a pair or a document that is wrong, else what the engine refused.
pub async fn run(
    client: &Client,
    verb: &Verb,
    words: &Words,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let path = address(verb.path, words.id.as_deref(), &words.query)?;
    let payload = if has_body(verb.method) {
        Some(body(words.json.as_deref(), &words.set)?)
    } else {
        None
    };
    let headers = revision(client, verb, words).await?;
    let method = Method::from_bytes(verb.method.as_bytes()).expect("a method of HTTP");
    let reply = client
        .send(method, &path, &headers, payload.as_ref())
        .await?;
    print(out, &reply.body);
    Ok(())
}
