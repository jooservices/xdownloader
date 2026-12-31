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
    /// The grammar from the API Book.
    filter: Option<String>,
    /// `added`, `name`, `size`, `state` or `place`; `-` turns it round.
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

fn sort(text: &str) -> Result<Sort, Problem> {
    let (down, name) = text
        .strip_prefix('-')
        .map_or((false, text), |rest| (true, rest));
    let by = match name {
        "added" => SortBy::Added,
        "name" => SortBy::Name,
        "size" => SortBy::Size,
        "state" => SortBy::State,
        "place" => SortBy::Place,
        other => return Err(filter(other, other)),
    };
    Ok(Sort { by, down })
}

fn number<T: std::str::FromStr>(field: &str, text: Option<&str>) -> Result<Option<T>, Problem> {
    text.map(|text| text.parse().map_err(|_| filter(field, field)))
        .transpose()
}

struct Clauses {
    states: Vec<State>,
    filters: Vec<(String, String)>,
    queue: Option<String>,
    group: Option<String>,
}

fn parsed(text: &str) -> Result<Clauses, Problem> {
    let clauses = xd_feature_library::parse(text).map_err(|field| filter(&field, &field))?;
    let mut states = Vec::new();
    let mut modules = Vec::new();
    let mut queue = None;
    let mut group = None;
    for clause in clauses {
        match clause {
            xd_feature_library::Clause::State(found) => states.extend(found),
            xd_feature_library::Clause::Queue(found) => queue = Some(found),
            xd_feature_library::Clause::Group(found) => group = Some(found),
            clause => modules.push(module_filter(clause)?),
        }
    }
    Ok(Clauses {
        states,
        filters: modules,
        queue,
        group,
    })
}

fn module_filter(clause: xd_feature_library::Clause) -> Result<(String, String), Problem> {
    use xd_feature_library::Clause;
    match clause {
        Clause::Site(value) => Ok(("site".into(), value)),
        Clause::SizeFrom(value) => Ok(("size_from".into(), value.to_string())),
        Clause::SizeTo(value) => Ok(("size_to".into(), value.to_string())),
        Clause::AddedWithin(value) => Ok(("added_within".into(), value.as_secs().to_string())),
        Clause::Duplicate(value) => Ok(("duplicate".into(), value.to_string())),
        Clause::Meaning(_) => Err(filter("filter", "meaning")),
        Clause::Tag(_) => Err(filter("filter", "tag")),
        Clause::Kind(_) => Err(filter("filter", "kind")),
        Clause::Missing(value) => Ok(("missing".into(), value.to_string())),
        Clause::State(_) | Clause::Queue(_) | Clause::Group(_) => Err(filter("filter", "filter")),
    }
}

/// The query of an operation on a filter text such as `state:failed`.
pub(super) fn matching(text: &str) -> Result<Query, Problem> {
    let clauses = parsed(text)?;
    Ok(Query {
        owner: Some(super::OWNER.to_owned()),
        states: clauses.states,
        filter: clauses.filters,
        queue: clauses.queue,
        group: clauses.group,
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
        let clauses = parsed(self.filter.as_deref().unwrap_or(""))?;
        let sort = given(&self.sort).map_or_else(|| Ok(Sort::default()), sort)?;
        if sort.by == SortBy::Place && clauses.queue.is_none() {
            return Err(filter("place", "place"));
        }
        Ok(Query {
            owner: Some(super::OWNER.to_owned()),
            states: clauses.states,
            filter: clauses.filters,
            queue: clauses.queue,
            group: clauses.group,
            search: given(&self.q).map(str::to_owned),
            sort,
            skip,
            after,
            limit: core_limit(limit),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_are_routed_and_meaning_waits_for_its_module() {
        let query = parsed(
            "site:example,queue:q,group:g,size_from:4,size_to:9,added_within:7d,duplicate:false",
        )
        .unwrap();
        assert_eq!(query.queue.as_deref(), Some("q"));
        assert_eq!(query.group.as_deref(), Some("g"));
        assert_eq!(query.filters.len(), 5);
        assert!(parsed("meaning:words").is_err());
    }

    #[test]
    fn missing_goes_to_the_store_as_a_word() {
        for (text, word) in [("missing:true", "true"), ("missing:false", "false")] {
            let query = parsed(text).unwrap();
            assert_eq!(query.filters, [("missing".to_owned(), word.to_owned())]);
        }
    }

    #[test]
    fn unavailable_filter_data_is_named_in_the_problem() {
        for (clause, name) in [
            (xd_feature_library::Clause::Meaning("x".into()), "meaning"),
            (xd_feature_library::Clause::Tag("x".into()), "tag"),
            (xd_feature_library::Clause::Kind("x".into()), "kind"),
        ] {
            let problem = module_filter(clause).unwrap_err();
            assert_eq!(problem.values["name"], name);
        }
    }
}
