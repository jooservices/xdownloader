//! A new click on a file whose download failed: the old download gets the new link.
use xd_core::control::{Snapshot, State};

/// What the browser showed for the clicked file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    /// File name.
    pub name: String,
    /// `None` while the size is unknown; an unknown size never proves the same file.
    pub size: Option<u64>,
}

/// Finds the failed download of the same file: same page, name and size.
///
/// `Ok(None)`: none fits, so the click is a new download. `Ok(Some(_))`: exactly one fits and gets
/// the new link. `Err(_)`: several fit, in the order of `failed`, and the user chooses.
pub fn same_download<'a>(
    seen: &Seen,
    page: &str,
    failed: &'a [Snapshot],
) -> Result<Option<&'a Snapshot>, Vec<&'a Snapshot>> {
    let mut fits: Vec<&Snapshot> = failed.iter().filter(|s| fits(seen, page, s)).collect();
    match fits.len() {
        0 | 1 => Ok(fits.pop()),
        _ => Err(fits),
    }
}

fn fits(seen: &Seen, page: &str, download: &Snapshot) -> bool {
    download.state == State::Failed
        && download.request.page.as_deref() == Some(page)
        && download.name == seen.name
        && seen.size.is_some()
        && download.size == seen.size
}
