//! Which folders may be added, and whether a folder is still used.

use std::fs;
use std::path::{Path, PathBuf};

use xd_core::control::{Downloads, Query, State};

/// Why a folder cannot be added: the value of `reason` in `folder.not_allowed`.
pub(crate) fn refusal(path: &Path, known: &[PathBuf]) -> Option<&'static str> {
    if !path.is_absolute() {
        return Some("relative");
    }
    let Ok(real) = fs::canonicalize(path) else {
        return Some("missing");
    };
    if !real.is_dir() {
        return Some("not_a_folder");
    }
    if known
        .iter()
        .any(|old| fs::canonicalize(old).is_ok_and(|old| old == real))
    {
        return Some("known");
    }
    let readonly = fs::metadata(&real).is_ok_and(|metadata| metadata.permissions().readonly());
    readonly.then_some("read_only")
}

/// Is a download that is not complete going to the folder `root`?
pub(crate) async fn in_use(downloads: &dyn Downloads, root: &str) -> bool {
    let mut query = Query {
        states: vec![
            State::Held,
            State::Queued,
            State::Running,
            State::Paused,
            State::Failed,
        ],
        limit: 500,
        ..Query::default()
    };
    loop {
        let page = downloads.list(query.clone()).await;
        if page.items.iter().any(|item| item.target.root == root) {
            return true;
        }
        match page.next {
            Some(next) => query.after = Some(next),
            None => return false,
        }
    }
}
