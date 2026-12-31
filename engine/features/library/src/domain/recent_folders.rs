//! The last folders used for Save to.
//!
//! A folder that is used again moves to the front. The list holds at most ten and never the same
//! folder twice.

use serde_json::{Value, json};

/// How many folders are kept.
const KEPT: usize = 10;

/// The key of the list in the settings of the library module.
pub const KEY: &str = "recent_folders";

/// JSON Schema of the library module. `recent_folders` starts empty; other keys belong to the
/// tickets that define them, and a patch may still carry them.
pub const SETTINGS_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "checksum": {
      "type": "boolean",
      "default": true
    },
    "signature": {
      "type": "boolean",
      "default": true
    },
    "scan": {
      "type": "string",
      "enum": ["off", "defender", "clamav", "auto"],
      "default": "off"
    },
    "extract": {
      "type": "boolean",
      "default": false
    },
    "remove_after_days": {
      "type": "integer",
      "minimum": 0,
      "maximum": 65535,
      "default": 0
    },
    "recent_folders": {
      "type": "array",
      "items": { "type": "string" },
      "maxItems": 10,
      "uniqueItems": true,
      "default": []
    }
  }
}"#;

/// Puts `folder` first. A folder that is already listed moves to the front and stays once. At most
/// ten folders are kept. An empty folder leaves the list as it is.
#[must_use]
pub fn remember(folders: &[String], folder: &str) -> Vec<String> {
    if folder.is_empty() {
        return folders.to_owned();
    }
    let mut next = vec![folder.to_owned()];
    for known in folders {
        if next.iter().any(|item| item == known) {
            continue;
        }
        if next.len() == KEPT {
            break;
        }
        next.push(known.clone());
    }
    next
}

/// The settings patch that records `folder` under [`KEY`] in `value`.
#[must_use]
pub fn remembered(value: &Value, folder: &str) -> Value {
    json!({ KEY: remember(&strings(value.get(KEY)), folder) })
}

/// The strings of a JSON array. Anything else, including a missing value, is an empty list.
fn strings(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
