//! Reads the bytes of a download that is not complete, for the list of the files of a ZIP.
//!
//! A range that is on the disk, according to the resume mark, is read from the unfinished file. Any
//! other range is asked from the server with the source and the lane that load the download, the
//! way [`crate::transfer`] asks for a part: there is no second client. What is fetched is not
//! written: the writer of the download owns the unfinished file.
use std::ops::Range;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::{Bytes, BytesMut};
use futures_util::StreamExt;
use xd_core::control::Failure;
use xd_core::files::FileHandle;
use xd_core::lane::Lane;
use xd_core::resume::SavedPiece;
use xd_core::source::{Item, Request, Source, SourceError, Transfer};
use xd_feature_library::domain::zip_index::RangeRead;

use crate::http::available;

/// The bytes that are read from the disk in one step.
const CHUNK: u64 = 256 * 1024;

/// What it takes to ask the server for a range: the source and the lane of the download, the
/// request, and the file as the resume mark knows it.
pub(crate) struct Remote {
    pub(crate) source: Arc<dyn Source>,
    pub(crate) lane: Arc<dyn Lane>,
    pub(crate) request: Request,
    pub(crate) item: Item,
}

impl Remote {
    async fn read(&self, range: Range<u64>) -> Result<Bytes, SourceError> {
        let Transfer::Ranged(ranged) = self.source.transfer() else {
            return Err(SourceError::Permanent(Failure::new("source.unsupported")));
        };
        let want = range.end - range.start;
        let opened = ranged
            .open(&self.request, &self.item, range.clone(), self.lane.as_ref())
            .await?;
        if opened.start != range.start {
            return Err(SourceError::Permanent(Failure::new("source.no_ranges")));
        }
        let mut stream = opened.stream;
        let mut got = BytesMut::new();
        while (got.len() as u64) < want {
            let Some(chunk) = stream.next().await else {
                return Err(SourceError::Transient {
                    reason: xd_core::source::TransientReason::Interrupted,
                    retry_after_secs: None,
                });
            };
            got.extend_from_slice(&chunk?);
        }
        got.truncate(usize::try_from(want).unwrap_or(usize::MAX));
        Ok(got.freeze())
    }
}

/// The unfinished file, or the finished one, with the parts of it that are on the disk.
pub(crate) struct PartFiles {
    /// The file; `None` when none is on the disk yet.
    pub(crate) disk: Option<Box<dyn FileHandle>>,
    /// What the resume mark says is written.
    pub(crate) pieces: Vec<SavedPiece>,
    /// How to ask the server, or why it cannot be asked.
    pub(crate) remote: Result<Remote, Failure>,
}

impl PartFiles {
    async fn local(disk: &dyn FileHandle, range: Range<u64>) -> Result<Bytes, SourceError> {
        let mut got = BytesMut::new();
        let mut at = range.start;
        while at < range.end {
            let len = u32::try_from((range.end - at).min(CHUNK)).unwrap_or(u32::MAX);
            let part = disk
                .read_at(at, len)
                .await
                .map_err(SourceError::Permanent)?;
            if part.is_empty() {
                return Err(SourceError::Permanent(Failure::new("file.missing")));
            }
            at += part.len() as u64;
            got.extend_from_slice(&part);
        }
        Ok(got.freeze())
    }
}

#[async_trait]
impl RangeRead for PartFiles {
    /// From the disk when all of `range` is written, else from the server.
    async fn read(&self, range: Range<u64>) -> Result<Bytes, SourceError> {
        if range.is_empty() {
            return Ok(Bytes::new());
        }
        let written = available(&self.pieces, range.clone()).as_ref() == Some(&range);
        match (&self.disk, written, &self.remote) {
            (Some(disk), true, _) => Self::local(disk.as_ref(), range).await,
            (_, _, Ok(remote)) => remote.read(range).await,
            (_, _, Err(failure)) => Err(SourceError::Permanent(failure.clone())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use xd_core::lane::{Endpoint, LaneError, Lanes, Stream};
    use xd_core::source::{Fit, ManagedSource, Opened, Probe, RangedSource};

    #[derive(Clone, Copy)]
    enum Mode {
        Whole,
        Short,
        Elsewhere,
        Refused,
        OwnTransfer,
    }

    /// A source that sends the byte `position % 251` for a range, or misbehaves.
    struct Fake(Mode);

    #[async_trait]
    impl Source for Fake {
        fn id(&self) -> &str {
            "fake"
        }

        fn fit(&self, _req: &Request) -> Fit {
            Fit::Generic
        }

        async fn probe(
            &self,
            _req: &Request,
            _lane: &dyn Lane,
        ) -> Result<xd_core::source::Probe, SourceError> {
            Ok(Probe {
                items: vec![],
                resumable: true,
            })
        }

        fn transfer(&self) -> Transfer<'_> {
            match self.0 {
                Mode::OwnTransfer => Transfer::Managed(self),
                _ => Transfer::Ranged(self),
            }
        }
    }

    #[async_trait]
    impl ManagedSource for Fake {
        async fn run(
            &self,
            _req: &Request,
            _lanes: &dyn Lanes,
            _cx: xd_core::source::Managed<'_>,
        ) -> Result<(), SourceError> {
            Ok(())
        }
    }

    #[async_trait]
    impl RangedSource for Fake {
        async fn open(
            &self,
            _req: &Request,
            item: &Item,
            range: Range<u64>,
            _lane: &dyn Lane,
        ) -> Result<Opened, SourceError> {
            let end = match self.0 {
                Mode::Short => range.start + 1,
                _ => range.end,
            };
            let start = match self.0 {
                Mode::Elsewhere => 0,
                _ => range.start,
            };
            if matches!(self.0, Mode::Refused) {
                return Err(SourceError::Changed);
            }
            let data: Vec<u8> = (range.start..end).map(pattern).collect();
            Ok(Opened {
                stream: stream::iter([Ok(Bytes::from(data))]).boxed(),
                start,
                size: item.size,
                validator: None,
            })
        }
    }

    struct NoLane;

    #[async_trait]
    impl Lane for NoLane {
        fn id(&self) -> &str {
            "none"
        }

        async fn lookup(&self, _host: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
            Ok(None)
        }

        async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
            Err(LaneError::Refused)
        }
    }

    /// A file in memory.
    struct Memory(Vec<u8>);

    #[async_trait]
    impl FileHandle for Memory {
        async fn write_at(&self, _offset: u64, _data: Bytes) -> Result<(), Failure> {
            Ok(())
        }

        async fn read_at(&self, offset: u64, len: u32) -> Result<Bytes, Failure> {
            let from = usize::try_from(offset).unwrap().min(self.0.len());
            let to = (from + len as usize).min(self.0.len());
            Ok(Bytes::copy_from_slice(&self.0[from..to]))
        }

        async fn sync(&self) -> Result<(), Failure> {
            Ok(())
        }
    }

    fn pattern(position: u64) -> u8 {
        u8::try_from(position % 251).unwrap()
    }

    fn remote(mode: Mode) -> Result<Remote, Failure> {
        Ok(Remote {
            source: Arc::new(Fake(mode)),
            lane: Arc::new(NoLane),
            request: Request::default(),
            item: Item {
                name: "a".into(),
                size: Some(1_000_000),
                validator: None,
                modified: None,
                content_type: None,
                digests: vec![],
                mirrors: vec![],
            },
        })
    }

    /// 600 000 bytes are on the disk (more than one step of reading); the rest is on the server.
    fn files(remote: Result<Remote, Failure>, disk: bool) -> PartFiles {
        let data: Vec<u8> = (0..600_000).map(pattern).collect();
        PartFiles {
            disk: disk.then(|| Box::new(Memory(data)) as Box<dyn FileHandle>),
            pieces: vec![SavedPiece {
                start: 0,
                end: 1_000_000,
                done: 600_000,
            }],
            remote,
        }
    }

    fn expected(range: Range<u64>) -> Vec<u8> {
        range.map(pattern).collect()
    }

    #[tokio::test]
    async fn what_is_written_is_read_from_the_disk_and_the_rest_from_the_server() {
        let reader = files(remote(Mode::Whole), true);
        let near = reader.read(10..500_000).await.unwrap();
        assert_eq!(near.as_ref(), expected(10..500_000));
        let far = reader.read(900_000..900_100).await.unwrap();
        assert_eq!(far.as_ref(), expected(900_000..900_100));
        // Partly written counts as not written: the whole range is asked from the server.
        let both = reader.read(599_990..600_010).await.unwrap();
        assert_eq!(both.as_ref(), expected(599_990..600_010));
        assert!(reader.read(5..5).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_file_that_is_shorter_than_the_mark_says_is_file_missing() {
        let mut reader = files(remote(Mode::Whole), true);
        reader.disk = Some(Box::new(Memory(vec![1; 10])));
        let Err(SourceError::Permanent(failure)) = reader.read(0..100).await else {
            panic!("a short file");
        };
        assert_eq!(failure.code, "file.missing");
    }

    #[tokio::test]
    async fn a_range_that_cannot_be_asked_is_an_error_of_the_source() {
        let cases = [
            (Mode::Short, "interrupted"),
            (Mode::Elsewhere, "source.no_ranges"),
            (Mode::OwnTransfer, "source.unsupported"),
            (Mode::Refused, "changed"),
        ];
        for (mode, want) in cases {
            let reader = files(remote(mode), false);
            let error = reader.read(700_000..700_010).await.unwrap_err();
            let text = match error {
                SourceError::Transient { .. } => "interrupted".to_owned(),
                SourceError::Changed => "changed".to_owned(),
                SourceError::Permanent(failure) => failure.code,
                SourceError::AuthRequired => "sign_in".to_owned(),
            };
            assert_eq!(text, want);
        }
    }

    #[tokio::test]
    async fn without_a_source_the_reason_is_given_and_a_missing_file_is_asked_from_the_server() {
        let reader = files(Err(Failure::new("lane.none")), true);
        let Err(SourceError::Permanent(failure)) = reader.read(700_000..700_010).await else {
            panic!("no source");
        };
        assert_eq!(failure.code, "lane.none");
        let reader = files(remote(Mode::Whole), false);
        let got = reader.read(0..100).await.unwrap();
        assert_eq!(got.as_ref(), expected(0..100));
    }
}
