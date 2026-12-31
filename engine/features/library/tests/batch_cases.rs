//! Shared batch pattern and line cases that the Web UI tests too.

use serde::Deserialize;
use xd_feature_library::domain::batch::{BatchError, expand, lines};

const CASES: &str = include_str!("../../../../api/batch-cases.json");

#[derive(Deserialize)]
struct Table {
    expand: Vec<ExpandCase>,
    lines: Vec<LinesCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExpandCase {
    name: String,
    pattern: String,
    limit: usize,
    links: Option<Vec<String>>,
    too_many: Option<usize>,
    pattern_error: Option<usize>,
}

#[derive(Deserialize)]
struct LinesCase {
    name: String,
    text: String,
    entries: Vec<LineEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum LineEntry {
    Ok(String),
    Err(usize),
}

impl ExpandCase {
    fn expected(&self) -> Result<Vec<String>, BatchError> {
        if let Some(limit) = self.too_many {
            return Err(BatchError::TooMany { limit });
        }
        if let Some(position) = self.pattern_error {
            return Err(BatchError::Pattern { position });
        }
        Ok(self.links.clone().expect("links in expand case"))
    }
}

impl LineEntry {
    fn into_result(self) -> Result<String, usize> {
        match self {
            Self::Ok(value) => Ok(value),
            Self::Err(line) => Err(line),
        }
    }
}

fn load_table() -> Table {
    serde_json::from_str(CASES).expect("valid batch cases table")
}

#[test]
fn shared_expand_cases_match_ac1() {
    let table = load_table();
    assert!(!table.expand.is_empty());
    for case in table.expand {
        let actual = expand(&case.pattern, case.limit);
        assert_eq!(actual, case.expected(), "{}", case.name);
    }
}

#[test]
fn shared_lines_cases_match_ac1() {
    let table = load_table();
    assert!(!table.lines.is_empty());
    for case in table.lines {
        let expected: Vec<Result<String, usize>> = case
            .entries
            .into_iter()
            .map(LineEntry::into_result)
            .collect();
        assert_eq!(lines(&case.text), expected, "{}", case.name);
    }
}
