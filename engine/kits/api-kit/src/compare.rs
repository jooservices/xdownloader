//! Compares the description of the code with the approved file: every operation of the code must be
//! in the file with the same input, output and errors.

use std::collections::BTreeSet;

use serde_json::Value;

const PREFIX: &str = "/api/v1";
const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];
const DEPTH: usize = 6;

/// What the code says and the file does not, one line each; empty when the file is up to date.
///
/// `code` has the paths with `/api/v1`; the approved file has them relative to its server.
#[must_use]
pub fn compare(code: &Value, approved: &Value) -> Vec<String> {
    let mut report = Vec::new();
    let Some(paths) = code["paths"].as_object() else {
        return report;
    };
    for (path, item) in paths {
        let short = path.strip_prefix(PREFIX).unwrap_or(path);
        for method in METHODS.iter().filter(|m| item.get(**m).is_some()) {
            let name = format!("{} {path}", method.to_uppercase());
            let wanted = &approved["paths"][short][*method];
            if wanted.is_null() {
                report.push(format!("{name}: not in api/openapi.yaml"));
                continue;
            }
            let known = facts(approved, wanted);
            for fact in facts(code, &item[*method]).difference(&known) {
                report.push(format!("{name}: {fact} is not in api/openapi.yaml"));
            }
        }
    }
    report
}

/// The look-up of `{"$ref": "#/a/b"}` in the document; a reference that is not there stays as it is.
fn resolve<'a>(root: &'a Value, value: &'a Value) -> &'a Value {
    value["$ref"]
        .as_str()
        .and_then(|r| r.strip_prefix('#'))
        .and_then(|pointer| root.pointer(pointer))
        .unwrap_or(value)
}

fn unresolved(value: &Value) -> Option<String> {
    value["$ref"].as_str().map(|r| format!("unresolved {r}"))
}

/// Everything that an operation takes and gives, as lines of text.
fn facts(root: &Value, operation: &Value) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    let parameters = operation["parameters"].as_array().into_iter().flatten();
    for parameter in parameters {
        let found = resolve(root, parameter);
        set.extend(unresolved(found));
        if let Some(name) = found["name"].as_str() {
            let place = found["in"].as_str().unwrap_or("?");
            set.insert(format!("parameter {place} {name}"));
        }
    }
    let body = resolve(root, &operation["requestBody"]);
    schemas(root, body, "request", &mut set);
    let responses = operation["responses"].as_object().into_iter().flatten();
    for (status, response) in responses {
        let found = resolve(root, response);
        set.extend(unresolved(found));
        set.insert(format!("response {status}"));
        schemas(root, found, &format!("response {status}"), &mut set);
    }
    set
}

fn schemas(root: &Value, holder: &Value, label: &str, set: &mut BTreeSet<String>) {
    let contents = holder["content"].as_object().into_iter().flatten();
    for (_, content) in contents {
        flatten(root, &content["schema"], label, "", 0, set);
    }
}

fn kind(schema: &Value) -> String {
    match &schema["type"] {
        Value::String(one) => one.clone(),
        Value::Array(list) => list
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("|"),
        _ => "any".to_string(),
    }
}

/// One line per field, `a.b[]: string`, to a limited depth so a schema that holds itself ends.
fn flatten(
    root: &Value,
    schema: &Value,
    label: &str,
    field: &str,
    depth: usize,
    set: &mut BTreeSet<String>,
) {
    if depth > DEPTH {
        return;
    }
    let schema = resolve(root, schema);
    let next = depth + 1;
    let mut nested = false;
    for part in ["allOf", "oneOf", "anyOf"] {
        for branch in schema[part].as_array().into_iter().flatten() {
            nested = true;
            flatten(root, branch, label, field, next, set);
        }
    }
    for (name, property) in schema["properties"].as_object().into_iter().flatten() {
        nested = true;
        let path = if field.is_empty() {
            name.clone()
        } else {
            format!("{field}.{name}")
        };
        flatten(root, property, label, &path, next, set);
    }
    if schema["items"].is_object() {
        nested = true;
        flatten(
            root,
            &schema["items"],
            label,
            &format!("{field}[]"),
            next,
            set,
        );
    }
    if !nested {
        let name = if field.is_empty() { "value" } else { field };
        set.insert(format!("{label} field {name}: {}", kind(schema)));
    }
}
