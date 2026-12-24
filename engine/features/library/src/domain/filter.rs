use std::time::Duration;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use xd_core::control::State;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clause {
    Meaning(String),
    Site(String),
    Tag(String),
    Kind(String),
    State(Vec<State>),
    Queue(String),
    Group(String),
    SizeFrom(u64),
    SizeTo(u64),
    AddedWithin(Duration),
    Missing(bool),
    Duplicate(bool),
}

/// Lowercases and removes accents so a plain query can match a name with Vietnamese marks.
#[must_use]
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(|character| match character {
            'đ' | 'Đ' => "d".chars().collect::<Vec<_>>(),
            other => other.to_lowercase().collect(),
        })
        .nfd()
        .filter(|character| !is_combining_mark(*character))
        .collect()
}

/// Reads the comma-separated filters from the API. The error is the unrecognized field name.
pub fn parse(filter: &str) -> Result<Vec<Clause>, String> {
    filter
        .split(',')
        .filter(|part| !part.is_empty())
        .map(parse_clause)
        .collect()
}

fn parse_clause(part: &str) -> Result<Clause, String> {
    let Some((field, value)) = part.split_once(':') else {
        return Err(part.to_owned());
    };
    match field {
        "meaning" => Ok(Clause::Meaning(value.to_owned())),
        "site" => Ok(Clause::Site(value.to_owned())),
        "tag" => Ok(Clause::Tag(value.to_owned())),
        "kind" => Ok(Clause::Kind(value.to_owned())),
        "state" => states(value),
        "queue" => Ok(Clause::Queue(value.to_owned())),
        "group" => Ok(Clause::Group(value.to_owned())),
        "size_from" => value
            .parse()
            .map(Clause::SizeFrom)
            .map_err(|_| field.to_owned()),
        "size_to" => value
            .parse()
            .map(Clause::SizeTo)
            .map_err(|_| field.to_owned()),
        "added_within" => duration(value)
            .map(Clause::AddedWithin)
            .ok_or_else(|| field.to_owned()),
        "missing" => boolean(field, value).map(Clause::Missing),
        "duplicate" => boolean(field, value).map(Clause::Duplicate),
        other => Err(other.to_owned()),
    }
}

fn states(value: &str) -> Result<Clause, String> {
    value
        .split('|')
        .map(state)
        .collect::<Result<Vec<_>, _>>()
        .map(Clause::State)
}

fn state(value: &str) -> Result<State, String> {
    match value {
        "held" => Ok(State::Held),
        "queued" => Ok(State::Queued),
        "running" => Ok(State::Running),
        "paused" => Ok(State::Paused),
        "completed" => Ok(State::Completed),
        "failed" => Ok(State::Failed),
        _ => Err("state".to_owned()),
    }
}

fn duration(value: &str) -> Option<Duration> {
    let days = value.strip_suffix('d')?.parse::<u64>().ok()?;
    Some(Duration::from_secs(days.checked_mul(86_400)?))
}

fn boolean(field: &str, value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(field.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_removes_marks_and_maps_d_stroke() {
        assert_eq!(fold("Bài giảng Đặng"), "bai giang dang");
        assert_eq!(fold("plain"), "plain");
    }

    #[test]
    fn parses_every_filter_kind() {
        assert_eq!(
            parse("meaning:video,site:example,tag:linux,kind:video,state:running|failed,queue:q,group:g,size_from:1,size_to:9,added_within:7d,missing:true,duplicate:false").unwrap(),
            vec![
                Clause::Meaning("video".into()), Clause::Site("example".into()),
                Clause::Tag("linux".into()), Clause::Kind("video".into()),
                Clause::State(vec![State::Running, State::Failed]), Clause::Queue("q".into()),
                Clause::Group("g".into()), Clause::SizeFrom(1), Clause::SizeTo(9),
                Clause::AddedWithin(Duration::from_secs(604_800)), Clause::Missing(true),
                Clause::Duplicate(false),
            ]
        );
        assert_eq!(parse("").unwrap(), Vec::<Clause>::new());
        assert_eq!(
            parse("state:held|queued|running|paused|completed|failed").unwrap(),
            vec![Clause::State(vec![
                State::Held,
                State::Queued,
                State::Running,
                State::Paused,
                State::Completed,
                State::Failed,
            ])]
        );
    }

    #[test]
    fn reports_invalid_filter_names_and_values() {
        for (text, field) in [
            ("colour:red", "colour"),
            ("nonsense", "nonsense"),
            ("state:flying", "state"),
            ("size_from:no", "size_from"),
            ("size_to:no", "size_to"),
            ("added_within:7x", "added_within"),
            ("added_within:ad", "added_within"),
            ("added_within:18446744073709551615d", "added_within"),
            ("missing:yes", "missing"),
            ("duplicate:yes", "duplicate"),
            ("state:", "state"),
        ] {
            assert_eq!(parse(text).unwrap_err(), field);
        }
    }
}
