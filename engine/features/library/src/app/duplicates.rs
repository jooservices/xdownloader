//! Files with the same content under different names. The search only shows them; nothing is
//! deleted or changed.
//!
//! Three steps, each one only for the files that still look equal: the same size, the same first
//! and last 64 KiB, the same SHA-256.

use std::collections::HashMap;
use std::hash::Hash;
use std::io::SeekFrom;
use std::path::PathBuf;

use sha2::{Digest, Sha256};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use xd_core::control::{Failure, Stop};

/// How many bytes of the start and of the end the second step compares.
const EDGE: u64 = 64 * 1024;

/// A finished file of the library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// Id of the download the file belongs to.
    pub id: String,
    /// Where the file is.
    pub path: PathBuf,
    /// Its size in bytes.
    pub size: u64,
}

/// Puts the ids of files with the same content together. A group has at least two ids; files that
/// cannot be read are left out.
///
/// # Errors
/// `task.stopped` when `stop` was given before the search ended.
pub async fn groups(records: &[Record], stop: Stop) -> Result<Vec<Vec<String>>, Failure> {
    let by_size = split_keyed(records.iter().map(|r| (r, Some(r.size))).collect());
    let mut found = Vec::new();
    for same_size in by_size {
        let by_edges = refine(same_size, &stop, edges).await?;
        for same_edges in by_edges {
            found.extend(refine(same_edges, &stop, digest).await?);
        }
    }
    Ok(found
        .into_iter()
        .map(|group| group.into_iter().map(|r| r.id.clone()).collect())
        .collect())
}

/// Splits a set of files by what `key` tells of each one and keeps the parts of two or more.
async fn refine<'a, K, F, Fut>(
    files: Vec<&'a Record>,
    stop: &Stop,
    key: F,
) -> Result<Vec<Vec<&'a Record>>, Failure>
where
    K: Eq + Hash,
    F: Fn(&'a Record, Stop) -> Fut,
    Fut: std::future::Future<Output = Result<Option<K>, Failure>>,
{
    let mut keyed = Vec::new();
    for file in files {
        keyed.push((file, key(file, stop.clone()).await?));
    }
    Ok(split_keyed(keyed))
}

/// Groups by key in the order of first appearance; files without a key and parts of one are dropped.
fn split_keyed<K: Eq + Hash>(keyed: Vec<(&Record, Option<K>)>) -> Vec<Vec<&Record>> {
    let mut place: HashMap<K, usize> = HashMap::new();
    let mut parts: Vec<Vec<&Record>> = Vec::new();
    for (file, key) in keyed {
        let Some(key) = key else { continue };
        let next = parts.len();
        let at = *place.entry(key).or_insert(next);
        if at == next {
            parts.push(Vec::new());
        }
        parts[at].push(file);
    }
    parts.retain(|part| part.len() > 1);
    parts
}

fn check(stop: &Stop) -> Result<(), Failure> {
    if *stop.0.borrow() {
        Err(Failure::new("task.stopped"))
    } else {
        Ok(())
    }
}

/// The first and the last 64 KiB; `None` when the file cannot be read.
async fn edges(record: &Record, stop: Stop) -> Result<Option<Vec<u8>>, Failure> {
    check(&stop)?;
    Ok(read_edges(&record.path).await.ok())
}

async fn read_edges(path: &PathBuf) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(path).await?;
    let length = file.metadata().await?.len();
    let mut both = Vec::new();
    (&mut file).take(EDGE).read_to_end(&mut both).await?;
    file.seek(SeekFrom::Start(length.saturating_sub(EDGE)))
        .await?;
    file.read_to_end(&mut both).await?;
    Ok(both)
}

/// The SHA-256 of the whole file; `None` when the file cannot be read.
async fn digest(record: &Record, stop: Stop) -> Result<Option<[u8; 32]>, Failure> {
    let Ok(mut file) = File::open(&record.path).await else {
        return Ok(None);
    };
    let mut hash = Sha256::new();
    let mut chunk = vec![0_u8; 256 * 1024];
    loop {
        check(&stop)?;
        match file.read(&mut chunk).await {
            Ok(0) => return Ok(Some(hash.finalize().into())),
            Ok(read) => hash.update(&chunk[..read]),
            Err(_) => return Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::watch;

    fn record(path: PathBuf) -> Record {
        Record {
            id: "x".into(),
            path,
            size: 0,
        }
    }

    #[tokio::test]
    async fn a_missing_file_and_a_folder_have_no_digest() {
        let dir = tempfile::TempDir::new().unwrap();
        let (_tx, rx) = watch::channel(false);
        let stop = Stop(rx);
        let missing = record(dir.path().join("gone"));
        assert_eq!(digest(&missing, stop.clone()).await, Ok(None));
        let folder = record(dir.path().to_path_buf());
        assert_eq!(digest(&folder, stop).await, Ok(None));
    }
}
