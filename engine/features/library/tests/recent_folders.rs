//! The last ten folders used for Save to.

use serde_json::{Value, json};
use xd_feature_library::domain::recent_folders::{KEY, SETTINGS_SCHEMA, remember, remembered};

fn list(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn ac2_a_folder_used_again_moves_to_the_front_once() {
    let folders = list(&["a", "b", "c"]);
    assert_eq!(remember(&folders, "b"), list(&["b", "a", "c"]));
}

#[test]
fn an_empty_folder_leaves_the_list_as_it_is() {
    let folders = list(&["a", "a"]);
    assert_eq!(remember(&folders, ""), folders);
}

#[test]
fn a_new_folder_is_first_and_the_oldest_past_ten_goes() {
    let folders = list(&[
        "f10", "f09", "f08", "f07", "f06", "f05", "f04", "f03", "f02", "f01",
    ]);
    let next = remember(&folders, "f11");
    assert_eq!(
        next,
        list(&[
            "f11", "f10", "f09", "f08", "f07", "f06", "f05", "f04", "f03", "f02"
        ])
    );
    assert_eq!(next.len(), 10);
}

#[test]
fn a_folder_already_in_a_full_list_moves_once() {
    let folders = list(&[
        "f10", "f09", "f08", "f07", "f06", "f05", "f04", "f03", "f02", "f01",
    ]);
    assert_eq!(
        remember(&folders, "f05"),
        list(&[
            "f05", "f10", "f09", "f08", "f07", "f06", "f04", "f03", "f02", "f01"
        ])
    );
}

#[test]
fn an_older_copy_of_another_folder_is_kept_once() {
    assert_eq!(
        remember(&list(&["a", "b", "a"]), "c"),
        list(&["c", "a", "b"])
    );
}

#[test]
fn a_value_that_is_not_a_list_of_strings_counts_as_empty() {
    let patch = remembered(&json!({ KEY: ["a", 1, "a", "b"] }), "b");
    assert_eq!(patch[KEY], json!(["b", "a"]));
    assert_eq!(remembered(&json!({ KEY: "nope" }), "a")[KEY], json!(["a"]));
    assert_eq!(remembered(&json!({}), "a")[KEY], json!(["a"]));
    assert_eq!(remembered(&Value::Null, "a")[KEY], json!(["a"]));
}

#[test]
fn the_schema_starts_empty_and_keeps_at_most_ten() {
    let schema: Value = serde_json::from_str(SETTINGS_SCHEMA).expect("schema");
    let property = &schema["properties"][KEY];
    assert_eq!(property["maxItems"], 10);
    assert_eq!(property["default"], json!([]));
    assert_eq!(property["items"]["type"], "string");
    assert_eq!(property["uniqueItems"], true);
}
