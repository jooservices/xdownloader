//! A folder of a bucket: `ListObjectsV2` with `/` as the delimiter, in pages of 200.
use crate::{S3, Target, address, remote_of, time::parse_iso, wire, xml};
use async_trait::async_trait;
use xd_core::{
    lane::Lane,
    source::{Request, SourceError},
};
use xd_net_kit::{ListedEntry, Listing, PAGE};

/// The answer of a listing is read up to this size.
const LISTING_BODY: usize = 8 * 1024 * 1024;

/// The folder as a prefix of keys: no `/` in front, one `/` at the end, empty for the root.
fn prefix_of(path: &str) -> String {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}/")
    }
}

/// The key that sorts after everything inside the folder `cursor`, so that a page that ended
/// with a folder goes on after it, not inside it.
fn start_after(cursor: &str) -> String {
    if cursor.ends_with('/') {
        format!("{cursor}\u{10FFFF}")
    } else {
        cursor.to_owned()
    }
}

fn entry(path: String, folder: bool, size: Option<u64>, modified: Option<i64>) -> ListedEntry {
    let name = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    ListedEntry {
        name: name.to_owned(),
        path,
        folder,
        size,
        modified,
    }
}

/// The files and the folders of an answer. The object that stands for the folder itself is left
/// out.
fn entries(answer: &str, prefix: &str) -> Vec<ListedEntry> {
    let files = xml::blocks(answer, "Contents")
        .into_iter()
        .filter_map(|block| {
            let key = xml::first(block, "Key").filter(|key| key != prefix)?;
            let size = xml::first(block, "Size").and_then(|text| text.parse().ok());
            let modified = xml::first(block, "LastModified").and_then(|text| parse_iso(&text));
            Some(entry(key, false, size, modified))
        });
    let folders = xml::blocks(answer, "CommonPrefixes")
        .into_iter()
        .filter_map(|block| xml::first(block, "Prefix"))
        .map(|path| entry(path, true, None, None));
    let mut all: Vec<ListedEntry> = files.chain(folders).collect();
    all.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    all
}

#[async_trait]
impl Listing for S3 {
    async fn list(
        &self,
        at: &Request,
        path: &str,
        after: Option<&str>,
        lane: &dyn Lane,
    ) -> Result<(Vec<ListedEntry>, Option<String>), SourceError> {
        let remote = remote_of(at)?;
        let prefix = prefix_of(path);
        let mut link = address(&remote, "");
        {
            let mut query = link.query_pairs_mut();
            query.append_pair("list-type", "2");
            query.append_pair("delimiter", "/");
            query.append_pair("max-keys", &(PAGE + 1).to_string());
            if !prefix.is_empty() {
                query.append_pair("prefix", &prefix);
            }
            if let Some(cursor) = after {
                query.append_pair("start-after", &start_after(cursor));
            }
        }
        let target = Target {
            link,
            key: String::new(),
            region: remote.region,
        };
        let reply = self.fetch(at, &target, Vec::new(), lane).await?;
        let answer = wire::read(reply.body, LISTING_BODY)
            .await
            .ok_or_else(wire::interrupted)?;
        let mut page = entries(&answer, &prefix);
        let more =
            page.len() > PAGE || xml::first(&answer, "IsTruncated").as_deref() == Some("true");
        page.truncate(PAGE);
        let next = page.last().filter(|_| more).map(|last| last.path.clone());
        Ok((page, next))
    }
}
