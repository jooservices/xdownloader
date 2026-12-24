//! The query of `GET /downloads`: what the client asks for, in the words of the core.
use serde::Deserialize;
use utoipa::IntoParams;
use xd_core::control::{Query, Sort, SortBy, State};

use super::problem::ApiError;

/// The longest page the core gives.
const LONGEST: u16 = 500;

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
fn states(text: &str) -> Result<Vec<State>, ApiError> {
    let mut all = Vec::new();
    for part in text.split(',').filter(|part| !part.is_empty()) {
        let (key, value) = part.split_once(':').unwrap_or((part, ""));
        if key != "state" {
            return Err(ApiError::filter("filter", key));
        }
        for name in value.split('|') {
            all.push(state_of(name).ok_or_else(|| ApiError::filter("filter", "state"))?);
        }
    }
    Ok(all)
}

fn sort(text: &str) -> Result<Sort, ApiError> {
    let (down, name) = text
        .strip_prefix('-')
        .map_or((false, text), |rest| (true, rest));
    let by = match name {
        "added" => SortBy::Added,
        "name" => SortBy::Name,
        "size" => SortBy::Size,
        "state" => SortBy::State,
        other => return Err(ApiError::filter("sort", other)),
    };
    Ok(Sort { by, down })
}

fn number<T: std::str::FromStr>(field: &str, text: Option<&str>) -> Result<Option<T>, ApiError> {
    text.map(|text| text.parse().map_err(|_| ApiError::filter(field, field)))
        .transpose()
}

impl ListQuery {
    /// The query for the core. The route of a user always sets the owner; there are no users yet.
    pub(super) fn query(&self) -> Result<Query, ApiError> {
        let skip = number::<u32>("skip", given(&self.skip))?.unwrap_or(0);
        let limit = number::<u16>("limit", given(&self.limit))?;
        let after = given(&self.cursor).map(str::to_owned);
        if limit.is_some_and(|n| !(1..=LONGEST).contains(&n)) {
            return Err(ApiError::filter("limit", "limit"));
        }
        if after.is_some() && skip > 0 {
            return Err(ApiError::filter("skip", "skip"));
        }
        Ok(Query {
            owner: Some(super::OWNER.to_owned()),
            states: states(self.filter.as_deref().unwrap_or(""))?,
            search: given(&self.q).map(str::to_owned),
            sort: given(&self.sort).map_or_else(|| Ok(Sort::default()), sort)?,
            skip,
            after,
            limit: limit.unwrap_or(0),
            ..Query::default()
        })
    }
}
