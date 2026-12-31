//! Renames finished files inside allowed folders, as one step.
//!
//! Each file moves to a temporary name in its own folder, then to the new name. A swap
//! (`a` to `b` and `b` to `a`) therefore cannot erase a file. When the second step fails,
//! the temps go back to the old names.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use xd_core::control::Failure;
use xd_core::files::Place;

use crate::{DiskFiles, io_failure};

struct Move {
    source: PathBuf,
    temp: PathBuf,
    dest: PathBuf,
}

pub(super) fn apply(files: &DiskFiles, pairs: &[(Place, Place)]) -> Result<(), Failure> {
    let moves = planned(files, pairs)?;
    stage(&moves)?;
    if let Err(error) = commit(&moves) {
        restore(&moves);
        return Err(error);
    }
    Ok(())
}

fn planned(files: &DiskFiles, pairs: &[(Place, Place)]) -> Result<Vec<Move>, Failure> {
    let resolved = resolve(files, pairs)?;
    refuse_duplicates(&resolved)?;
    refuse_blocked(&resolved)?;
    let mut moves = Vec::with_capacity(resolved.len());
    for (index, (source, dest)) in resolved.into_iter().enumerate() {
        moves.push(Move {
            temp: temp_path(&source, index)?,
            source,
            dest,
        });
    }
    Ok(moves)
}

fn resolve(
    files: &DiskFiles,
    pairs: &[(Place, Place)],
) -> Result<Vec<(PathBuf, PathBuf)>, Failure> {
    let mut resolved = Vec::new();
    for (from, to) in pairs {
        let source = files.real_path(from)?;
        let dest = files.real_path(to)?;
        if source != dest {
            resolved.push((source, dest));
        }
    }
    Ok(resolved)
}

fn refuse_duplicates(resolved: &[(PathBuf, PathBuf)]) -> Result<(), Failure> {
    let mut sources = BTreeSet::new();
    let mut destinations = BTreeSet::new();
    for (source, dest) in resolved {
        if !sources.insert(source.clone()) || !destinations.insert(dest.clone()) {
            return Err(Failure::new("file.exists"));
        }
    }
    Ok(())
}

fn refuse_blocked(resolved: &[(PathBuf, PathBuf)]) -> Result<(), Failure> {
    let sources: BTreeSet<&Path> = resolved
        .iter()
        .map(|(source, _)| source.as_path())
        .collect();
    for (source, dest) in resolved {
        if !source.exists() {
            return Err(Failure::new("file.missing"));
        }
        if dest.exists() && !sources.contains(dest.as_path()) {
            return Err(Failure::new("file.exists"));
        }
    }
    Ok(())
}

fn temp_path(source: &Path, index: usize) -> Result<PathBuf, Failure> {
    let parent = source.parent().unwrap_or(source);
    for salt in 0..1000 {
        let name = format!(".{}.{index}.{salt}.xdl-rename", std::process::id());
        let path = parent.join(name);
        if !path.exists() {
            return Ok(path);
        }
    }
    Err(Failure::new("file.exists"))
}

fn stage(moves: &[Move]) -> Result<(), Failure> {
    for (done, item) in moves.iter().enumerate() {
        if let Err(error) = fs::rename(&item.source, &item.temp) {
            restore(&moves[..done]);
            return Err(io_failure(error));
        }
    }
    Ok(())
}

fn commit(moves: &[Move]) -> Result<(), Failure> {
    for item in moves {
        fs::rename(&item.temp, &item.dest).map_err(io_failure)?;
    }
    Ok(())
}

/// Puts every move back. A temp that is still there returns to the source. A dest that already
/// received its file returns to the source too.
fn restore(moves: &[Move]) {
    for item in moves.iter().rev() {
        if item.temp.exists() {
            let _ = fs::rename(&item.temp, &item.source);
        } else if item.dest.exists() && !item.source.exists() {
            let _ = fs::rename(&item.dest, &item.source);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let path = std::env::temp_dir().join(format!("xd-rename-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("scratch");
        path
    }

    #[test]
    fn a_failed_commit_puts_the_source_back() {
        let dir = scratch();
        let source = dir.join("a.txt");
        fs::write(&source, b"a").unwrap();
        let temp = dir.join(".held.xdl-rename");
        fs::rename(&source, &temp).unwrap();
        let blocked = dir.join("blocked");
        fs::write(&blocked, b"x").unwrap();
        let moves = vec![Move {
            source: source.clone(),
            temp,
            dest: blocked.join("nope"),
        }];
        assert!(commit(&moves).is_err());
        restore(&moves);
        assert_eq!(fs::read(&source).unwrap(), b"a");
        let _ = fs::remove_dir_all(&dir);
    }
}
