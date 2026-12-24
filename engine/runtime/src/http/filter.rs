//! The query of `GET /downloads`: what the client asks for, in the words of the core.
use serde::Deserialize;
use utoipa::IntoParams;
use xd_core::control::{Query, Sort, SortBy, State};

use super::problem::filter;
use xd_api_kit::Problem;

/// The parameters as they arrive; every one is text, so a wrong value is a Problem and not a rejection.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub(super) struct ListQuery {
    /// Part of the name or the site.
    q: Option<String>,
    /// `state:running|failed,...`
    filter: Option<String>,
    /// `added`, `name`, `size` or `state`; `-` turns it round.
    sort: Option<String>,
    /// `next` of the page before.
    cursor: Option<String>,
    /// Entries to leave out.
    skip: Option<String>,
    /// 1 to 500.
    #[param(value_type = Option<u16>)]
    limit: Option<String>,
}

/// A limit of the API kit as the limit of the core; both are at most 500.
pub(super) fn core_limit(limit: usize) -> u16 {
    u16::try_from(limit).unwrap_or(0)
}

/// A value that was given and is not empty.
fn given(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|text| !text.is_empty())
}

fn state_of(name: &str) -> Option<State> {
    [
        ("held", State::Held),
        ("queued", State::Queued),
        ("running", State::Running),
        ("paused", State::Paused),
        ("completed", State::Completed),
        ("failed", State::Failed),
    ]
    .into_iter()
    .find_map(|(text, state)| (text == name).then_some(state))
}

/// `state:running|failed,state:paused`; every other filter belongs to a module that stores its field.
fn states(text: &str) -> Result<Vec<State>, Problem> {
    let mut all = Vec::new();
    for part in text.split(',').filter(|part| !part.is_empty()) {
        let (key, value) = part.split_once(':').unwrap_or((part, ""));
        if key != "state" {
            return Err(filter("filter", key));
        }
        for name in value.split('|') {
            all.push(state_of(name).ok_or_else(|| filter("filter", "state"))?);
        }
    }
    Ok(all)
}

fn sort(text: &str) -> Result<Sort, Problem> {
    let (down, name) = text
        .strip_prefix('-')
        .map_or((false, text), |rest| (true, rest));
    let by = match name {
        "added" => SortBy::Added,
        "name" => SortBy::Name,
        "size" => SortBy::Size,
        "state" => SortBy::State,
        other => return Err(filter("sort", other)),
    };
    Ok(Sort { by, down })
}

fn number<T: std::str::FromStr>(field: &str, text: Option<&str>) -> Result<Option<T>, Problem> {
    text.map(|text| text.parse().map_err(|_| filter(field, field)))
        .transpose()
}

/// The query of an operation on a filter text such as `state:failed`: every download of the owner
/// that the filter finds, one page of the largest size at a time.
pub(super) fn matching(text: &str) -> Result<Query, Problem> {
    Ok(Query {
        owner: Some(super::OWNER.to_owned()),
        states: states(text)?,
        limit: core_limit(xd_api_kit::MAX_LIMIT),
        ..Query::default()
    })
}

impl ListQuery {
    /// The query for the core. The route of a user always sets the owner; there are no users yet.
    pub(super) fn query(&self) -> Result<Query, Problem> {
        let skip = number::<u32>("skip", given(&self.skip))?.unwrap_or(0);
        let limit = xd_api_kit::limit(number::<usize>("limit", given(&self.limit))?);
        let after = given(&self.cursor).map(str::to_owned);
        if after.is_some() && skip > 0 {
            return Err(filter("skip", "skip"));
        }
        Ok(Query {
            owner: Some(super::OWNER.to_owned()),
            states: states(self.filter.as_deref().unwrap_or(""))?,
            search: given(&self.q).map(str::to_owned),
            sort: given(&self.sort).map_or_else(|| Ok(Sort::default()), sort)?,
            skip,
            after,
            limit: core_limit(limit),
            ..Query::default()
        })
    }
}
