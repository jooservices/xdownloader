//! The check that every operation of the API has a command, or a reason why it has none.
use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_yaml_ng::Value;

use super::table::Op;

/// A command and the operations of the API that it calls.
#[derive(Debug, PartialEq, Eq)]
pub struct CommandInfo {
    pub name: &'static str,
    pub operations: &'static [Op],
}

/// The paths of `openapi.yaml`, which is all that the check needs of it.
#[derive(Debug, Deserialize)]
pub struct OpenApi {
    paths: BTreeMap<String, BTreeMap<String, Value>>,
}

/// The keys below a path that are an operation; the others (`parameters`, ...) are not.
const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

impl OpenApi {
    /// The paths of the document.
    ///
    /// # Errors
    /// The text of the error when the document is no YAML with `paths`.
    pub fn parse(text: &str) -> Result<Self, String> {
        serde_yaml_ng::from_str(text).map_err(|why| why.to_string())
    }

    /// Every operation as `METHOD /path`, for example `GET /downloads/{id}`.
    #[must_use]
    pub fn operations(&self) -> Vec<String> {
        let mut found = Vec::new();
        for (path, methods) in &self.paths {
            for method in methods.keys().filter(|key| METHODS.contains(&key.as_str())) {
                found.push(format!("{} {path}", method.to_uppercase()));
            }
        }
        found
    }
}

/// The operations of `api` that no command calls and that `left_out` does not name with a reason,
/// as `METHOD /path`.
#[must_use]
pub fn missing(api: &OpenApi, commands: &[CommandInfo], left_out: &[(&str, &str)]) -> Vec<String> {
    let called = commands
        .iter()
        .flat_map(|command| command.operations)
        .map(|(method, path)| format!("{method} {path}"));
    let named = left_out
        .iter()
        .map(|(operation, _)| (*operation).to_owned());
    let known: BTreeSet<String> = called.chain(named).collect();
    api.operations()
        .into_iter()
        .filter(|operation| !known.contains(operation))
        .collect()
}

const VIEW: &str = "a view for the web UI, not an action";
const FILE: &str = "the answer is a file, not JSON";
const SECRET: &str = "a secret must not be typed as an argument";
const NONE: &str = "no word for it in XDWL-328; the nouns of that ticket do not hold it";

/// The operations that have no command, each with the reason.
pub const LEFT_OUT: &[(&str, &str)] = &[
    ("GET /health", VIEW),
    ("GET /capabilities", VIEW),
    ("POST /probes", NONE),
    ("DELETE /probes/{id}", NONE),
    ("GET /probes/{id}/content", NONE),
    ("GET /storage/roots", NONE),
    ("POST /storage/roots", NONE),
    ("DELETE /storage/roots/{id}", NONE),
    ("POST /operations", NONE),
    ("GET /operations/{id}", NONE),
    ("POST /operations/{id}/reversals", NONE),
    ("GET /credentials", SECRET),
    ("POST /credentials", SECRET),
    ("DELETE /credentials/{id}", SECRET),
    ("POST /cookies", SECRET),
    ("GET /certificates", SECRET),
    ("POST /certificates", SECRET),
    ("DELETE /certificates/{id}", SECRET),
    ("GET /summary", VIEW),
    ("GET /downloads/{id}/content", FILE),
    ("GET /saved-filters", VIEW),
    ("POST /saved-filters", VIEW),
    ("PATCH /saved-filters/{id}", VIEW),
    ("DELETE /saved-filters/{id}", VIEW),
    ("GET /me/preferences", VIEW),
    ("PATCH /me/preferences", VIEW),
    ("POST /sessions", VIEW),
    ("DELETE /sessions/current", VIEW),
    ("PATCH /sessions/current", VIEW),
    ("PUT /me/password", VIEW),
    ("POST /setup", VIEW),
    ("GET /clients", NONE),
    ("POST /clients", NONE),
    ("DELETE /clients/{id}", NONE),
    ("POST /repairs", NONE),
    ("POST /captures", NONE),
    ("GET /captures/{id}", NONE),
    ("DELETE /captures/{id}", NONE),
    ("GET /captures/missed", NONE),
    ("POST /captures/missed", NONE),
    ("GET /capture-policy", NONE),
    ("PATCH /capture-policy", NONE),
    ("POST /resolutions", NONE),
    ("GET /resolutions/{id}", NONE),
    ("PATCH /downloads/{id}/files", NONE),
    ("GET /stats", VIEW),
    ("GET /groups", NONE),
    ("POST /groups", NONE),
    ("PATCH /groups/{id}", NONE),
    ("DELETE /groups/{id}", NONE),
    ("GET /settings-backups/{id}/file", FILE),
    ("GET /updates", NONE),
    ("POST /updates", NONE),
    ("GET /remotes", NONE),
    ("POST /remotes", NONE),
    ("PATCH /remotes/{id}", NONE),
    ("DELETE /remotes/{id}", NONE),
    ("GET /remotes/{id}/entries", NONE),
    ("POST /remotes/{id}/host-keys", NONE),
    ("GET /crawls", NONE),
    ("POST /crawls", NONE),
    ("GET /crawls/{id}", NONE),
    ("PATCH /crawls/{id}", NONE),
    ("GET /crawls/{id}/files", NONE),
    ("GET /crawl-templates", NONE),
    ("POST /crawl-templates", NONE),
    ("DELETE /crawl-templates/{id}", NONE),
    ("POST /link-checks", NONE),
    ("GET /tools", NONE),
    ("PUT /tools/{name}", NONE),
    ("GET /signature-keys", SECRET),
    ("POST /signature-keys", SECRET),
    ("DELETE /signature-keys/{id}", SECRET),
    ("POST /downloads/{id}/packages", NONE),
    ("POST /packages", NONE),
    ("POST /offline-deliveries", NONE),
    ("GET /subscriptions", NONE),
    ("POST /subscriptions", NONE),
    ("PATCH /subscriptions/{id}", NONE),
    ("DELETE /subscriptions/{id}", NONE),
    ("POST /error-reports", NONE),
    ("GET /downloads/{id}/torrent/peers", NONE),
    ("GET /downloads/{id}/torrent/trackers", NONE),
    ("GET /downloads/{id}/torrent", NONE),
    ("PATCH /downloads/{id}/torrent", NONE),
    ("POST /torrents", NONE),
    ("GET /torrents/{id}", NONE),
    ("DELETE /torrents/{id}", NONE),
    ("GET /torrents/{id}/file", FILE),
    ("POST /mirror-tests", NONE),
    ("POST /pairings", NONE),
    ("GET /pairings/{code}", NONE),
    ("POST /pairings/{code}/claims", NONE),
    ("GET /pairings/{code}/installer", FILE),
    ("GET /pairings/{code}/package", FILE),
    ("GET /pairings/{code}/authority", FILE),
    ("GET /network-tests", NONE),
    ("POST /network-tests", NONE),
    ("GET /jobs", NONE),
    ("POST /jobs", NONE),
    ("PUT /jobs/{id}", NONE),
    ("DELETE /jobs/{id}", NONE),
    ("GET /jobs/{id}/runs", NONE),
    ("POST /jobs/{id}/runs", NONE),
    ("GET /steps", NONE),
    ("GET /docs", VIEW),
    ("GET /webhooks", NONE),
    ("POST /webhooks", NONE),
    ("PATCH /webhooks/{id}", NONE),
    ("DELETE /webhooks/{id}", NONE),
    ("POST /webhooks/{id}/tests", NONE),
    ("PUT /configuration", NONE),
    ("GET /policy", NONE),
    ("PUT /policy", NONE),
    ("GET /users", NONE),
    ("POST /users", NONE),
    ("PATCH /users/{id}", NONE),
    ("DELETE /users/{id}", NONE),
    ("PUT /me/lock-code", VIEW),
    ("GET /audit-entries", NONE),
    ("GET /sessions/oidc", VIEW),
    ("GET /sessions/oidc/callback", VIEW),
    ("GET /notification-rules", NONE),
    ("PUT /notification-rules", NONE),
    ("POST /notification-tests", NONE),
    ("GET /proposals", NONE),
    ("POST /proposals", NONE),
    ("GET /proposals/{id}", NONE),
    ("PATCH /proposals/{id}", NONE),
    ("POST /ai-previews", NONE),
    ("POST /file-insights", NONE),
    ("GET /file-insights/{id}", NONE),
    ("GET /downloads/{id}/alternatives", NONE),
    ("POST /downloads/{id}/explanations", NONE),
    ("GET /plugins", NONE),
    ("POST /plugins", NONE),
    ("GET /plugin-catalog", NONE),
    ("PATCH /plugins/{id}", NONE),
    ("DELETE /plugins/{id}", NONE),
];

#[cfg(test)]
mod tests {
    use super::super::{
        backup, category, downloads, export, import, lane, node, open, queue, schedule, settings,
        show, site, watch,
    };
    use super::*;

    /// The commands of the program, with the operations that they call.
    fn commands() -> Vec<CommandInfo> {
        let mut all = downloads::INFOS.into_iter().collect::<Vec<_>>();
        all.extend([show::INFO, open::INFO, watch::INFO]);
        all.extend([
            queue::INFO,
            schedule::INFO,
            category::INFO,
            site::INFO,
            lane::INFO,
            node::INFO,
            settings::INFO,
            backup::INFO,
            export::INFO,
            import::INFO,
        ]);
        all
    }

    fn the_api() -> String {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/openapi.yaml");
        std::fs::read_to_string(file).unwrap().replace("\r\n", "\n")
    }

    /// The document with one more operation: `POST /things`.
    fn with_things(text: &str) -> String {
        let more = "\npaths:\n  /things:\n    post:\n      operationId: postThings\n";
        text.replacen("\npaths:\n", more, 1)
    }

    #[test]
    fn test_ac1_a_new_operation_fails_the_check_until_it_has_a_command() {
        let api = OpenApi::parse(&with_things(&the_api())).unwrap();
        assert_eq!(missing(&api, &commands(), LEFT_OUT), ["POST /things"]);
    }

    #[test]
    fn test_ac1_an_operation_that_is_left_out_with_a_reason_passes() {
        let api = OpenApi::parse(&with_things(&the_api())).unwrap();
        let mut left = LEFT_OUT.to_vec();
        left.push(("POST /things", "for the test"));
        assert!(missing(&api, &commands(), &left).is_empty());
        let thing = [CommandInfo {
            name: "thing",
            operations: &[("POST", "/things")],
        }];
        let mut all = commands();
        all.extend(thing);
        assert_eq!(missing(&api, &all, LEFT_OUT), Vec::<String>::new());
    }

    #[test]
    fn every_operation_of_the_api_has_a_command_or_a_reason() {
        let api = OpenApi::parse(&the_api()).unwrap();
        assert_eq!(missing(&api, &commands(), LEFT_OUT), Vec::<String>::new());
    }

    #[test]
    fn a_command_and_a_reason_name_only_operations_that_exist_and_none_twice() {
        let api = OpenApi::parse(&the_api()).unwrap();
        let real: BTreeSet<String> = api.operations().into_iter().collect();
        let called: BTreeSet<String> = commands()
            .into_iter()
            .flat_map(|command| command.operations.iter())
            .map(|(method, path)| format!("{method} {path}"))
            .collect();
        let mut named = BTreeSet::new();
        for (operation, reason) in LEFT_OUT {
            assert!(real.contains(*operation), "{operation} is not in the API");
            assert!(named.insert(*operation), "{operation} is named twice");
            assert!(!called.contains(*operation), "{operation} has a command");
            assert!(!reason.is_empty());
        }
        for operation in &called {
            assert!(real.contains(operation), "{operation} is not in the API");
        }
    }

    #[test]
    fn only_methods_are_operations() {
        let text = "paths:\n  /a:\n    parameters: []\n    get: {}\n    delete: {}\n";
        let api = OpenApi::parse(text).unwrap();
        assert_eq!(api.operations(), ["DELETE /a", "GET /a"]);
    }

    #[test]
    fn a_document_without_paths_is_an_error() {
        assert!(OpenApi::parse("openapi: 3.1.0\n").is_err());
    }

    #[test]
    fn every_command_has_a_unique_name() {
        let mut names = BTreeSet::new();
        for command in commands() {
            assert!(names.insert(command.name), "{}", command.name);
        }
    }
}
