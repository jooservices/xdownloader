//! Path patterns, with the cases that the Web UI tests too.

use serde_json::Value;
use xd_feature_library::domain::pattern::{PatternError, Words, expand};

const CASES: &str = include_str!("../../../../api/pattern-cases.json");

fn text(value: &Value) -> String {
    value.as_str().expect("a text").to_owned()
}

fn words(value: &Value) -> Words {
    Words {
        kind: text(&value["kind"]),
        year: text(&value["year"]),
        month: text(&value["month"]),
        site: text(&value["site"]),
        name: text(&value["name"]),
    }
}

fn expected_path(case: &Value) -> String {
    #[cfg(windows)]
    if let Some(path) = case["windowsPath"].as_str() {
        return path.to_owned();
    }
    text(&case["path"])
}

fn expected(case: &Value) -> Result<String, PatternError> {
    if let Some(word) = case["unknownWord"].as_str() {
        Err(PatternError::UnknownWord(word.to_owned()))
    } else if case["outside"] == true {
        Err(PatternError::Outside)
    } else {
        Ok(expected_path(case))
    }
}

#[test]
fn the_shared_cases_give_their_results_ac1_ac2() {
    let cases: Vec<Value> = serde_json::from_str(CASES).expect("the cases");
    assert!(!cases.is_empty());
    for case in cases {
        let result = expand(&text(&case["pattern"]), &words(&case["words"]));
        assert_eq!(result, expected(&case), "{}", case["name"]);
    }
}

#[test]
fn a_part_is_cleaned_for_the_system_of_the_engine_ac1() {
    let words = Words {
        kind: "a:b".to_owned(),
        year: String::new(),
        month: String::new(),
        site: String::new(),
        name: "CON".to_owned(),
    };
    let result = expand("{type}/{name}", &words).expect("a path");
    let expected = if cfg!(windows) { "a_b/_CON" } else { "a:b/CON" };
    assert_eq!(result, expected);
}
