//! Which parts of a file are still to load: the answer of "Can we continue?" in the Engine Rules,
//! as far as the engine knows it today.
use xd_core::control::Failure;
use xd_core::resume::{Mark, SavedPiece};
use xd_core::source::Item;

/// The longest part that one request asks for, and the number of bytes after which the mark is saved.
/// Until the planner of XDWL-133 exists, one worker loads the parts one after the other.
pub(super) const PIECE: u64 = 64 * 1024 * 1024;

/// The parts of the file, in the order they are loaded.
pub(super) struct Layout {
    /// Sorted, never overlapping; `done` says how much of each is on the disk.
    pub(super) pieces: Vec<SavedPiece>,
    /// No usable data is on the disk: the unfinished file has to be made again.
    pub(super) fresh: bool,
}

/// All of a file of `size` bytes, nothing done.
pub(super) fn split(size: u64) -> Vec<SavedPiece> {
    (0..size.div_ceil(PIECE))
        .map(|n| SavedPiece {
            start: n * PIECE,
            end: ((n + 1) * PIECE).min(size),
            done: 0,
        })
        .collect()
}

/// What to load now. A mark counts only when the server can send parts; when the file on the server
/// is another one the data stays and the answer is `source.changed`.
pub(super) fn decide(
    mark: Option<&Mark>,
    item: &Item,
    size: u64,
    resumable: bool,
) -> Result<Layout, Failure> {
    let usable = mark.filter(|mark| resumable && !mark.pieces.is_empty());
    let Some(mark) = usable else {
        return Ok(start_over(size));
    };
    if changed(mark, item, size) {
        return Err(Failure::new("source.changed"));
    }
    Ok(Layout {
        pieces: mark.pieces.clone(),
        fresh: false,
    })
}

pub(super) fn start_over(size: u64) -> Layout {
    Layout {
        pieces: split(size),
        fresh: true,
    }
}

/// The size, the version or the date of the file is not the one the mark was made for.
fn changed(mark: &Mark, item: &Item, size: u64) -> bool {
    let other_version = match (&mark.validator, &item.validator) {
        (Some(old), Some(new)) => old.value != new.value,
        _ => false,
    };
    let other_date = match (mark.modified, item.modified) {
        (Some(old), Some(new)) => old != new,
        _ => false,
    };
    mark.size != Some(size) || other_version || other_date
}

#[cfg(test)]
mod tests {
    use super::*;
    use xd_core::resume::Validator;

    fn item(validator: Option<&str>, modified: Option<i64>) -> Item {
        Item {
            name: "a".into(),
            size: Some(100),
            validator: validator.map(|value| Validator {
                value: value.into(),
                strong: true,
            }),
            modified,
            content_type: None,
            digests: vec![],
            mirrors: vec![],
        }
    }

    fn mark(validator: Option<&str>, modified: Option<i64>, size: u64) -> Mark {
        Mark {
            version: 1,
            validator: validator.map(|value| Validator {
                value: value.into(),
                strong: true,
            }),
            size: Some(size),
            modified,
            pieces: vec![SavedPiece {
                start: 0,
                end: size,
                done: 10,
            }],
        }
    }

    #[test]
    fn a_file_is_cut_into_parts_of_64_mib() {
        let size = PIECE * 2 + 5;
        let pieces = split(size);
        assert_eq!(pieces.len(), 3);
        assert_eq!((pieces[1].start, pieces[1].end), (PIECE, PIECE * 2));
        assert_eq!((pieces[2].start, pieces[2].end), (PIECE * 2, size));
        assert!(pieces.iter().all(|piece| piece.done == 0));
        assert!(split(0).is_empty());
        assert_eq!(split(PIECE).len(), 1);
    }

    #[test]
    fn without_a_mark_or_without_parts_it_starts_over() {
        let it = item(None, None);
        let none = decide(None, &it, 100, true).unwrap();
        assert!(none.fresh);
        let marked = mark(None, None, 100);
        assert!(decide(Some(&marked), &it, 100, false).unwrap().fresh);
        let mut empty = mark(None, None, 100);
        empty.pieces.clear();
        assert!(decide(Some(&empty), &it, 100, true).unwrap().fresh);
    }

    #[test]
    fn the_same_file_goes_on_where_the_mark_says() {
        let marked = mark(Some("\"a\""), Some(5), 100);
        let it = item(Some("\"a\""), Some(5));
        let layout = decide(Some(&marked), &it, 100, true).unwrap();
        assert!(!layout.fresh);
        assert_eq!(layout.pieces[0].done, 10);
        let unknown = item(None, None);
        assert!(!decide(Some(&marked), &unknown, 100, true).unwrap().fresh);
    }

    #[test]
    fn another_size_version_or_date_is_source_changed() {
        let marked = mark(Some("\"a\""), Some(5), 100);
        let others = [
            (item(Some("\"a\""), Some(5)), 101),
            (item(Some("\"b\""), Some(5)), 100),
            (item(Some("\"a\""), Some(6)), 100),
        ];
        for (it, size) in others {
            let error = decide(Some(&marked), &it, size, true).err().unwrap();
            assert_eq!(error.code, "source.changed");
        }
    }
}
