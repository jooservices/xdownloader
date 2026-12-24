//! The parts of an archive read one after the other as one stream.
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;

/// Several files that are read as one, with a position that can move.
pub(crate) struct Parts {
    files: Vec<(File, u64)>,
    total: u64,
    pos: u64,
}

impl Parts {
    pub(crate) fn open(paths: &[PathBuf]) -> io::Result<Self> {
        let mut files = Vec::with_capacity(paths.len());
        let mut total = 0;
        for path in paths {
            let file = File::open(path)?;
            let len = file.metadata().map_or(0, |meta| meta.len());
            total += len;
            files.push((file, len));
        }
        Ok(Self {
            files,
            total,
            pos: 0,
        })
    }
}

impl Read for Parts {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let pos = self.pos;
        let mut start = 0;
        for (file, len) in &mut self.files {
            let end = start + *len;
            if pos < end {
                let want = buf
                    .len()
                    .min(usize::try_from(end - pos).unwrap_or(usize::MAX));
                return file
                    .seek(SeekFrom::Start(pos - start))
                    .and_then(|_| file.read(&mut buf[..want]))
                    .inspect(|read| self.pos += *read as u64);
            }
            start = end;
        }
        Ok(0)
    }
}

impl Seek for Parts {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::End(delta) => i128::from(self.total) + i128::from(delta),
            SeekFrom::Current(delta) => i128::from(self.pos) + i128::from(delta),
        };
        let target = u64::try_from(target)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "before the start"))?;
        self.pos = target;
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn two(dir: &std::path::Path) -> Parts {
        let paths = [dir.join("a"), dir.join("b")];
        fs::write(&paths[0], b"abc").unwrap();
        fs::write(&paths[1], b"defg").unwrap();
        Parts::open(&paths).unwrap()
    }

    #[test]
    fn the_parts_are_read_as_one_stream_and_end_after_the_last() {
        let dir = tempfile::tempdir().unwrap();
        let mut parts = two(dir.path());
        let mut all = Vec::new();
        parts.read_to_end(&mut all).unwrap();
        assert_eq!(all, b"abcdefg");
        assert_eq!(parts.read(&mut [0; 4]).unwrap(), 0);
    }

    #[test]
    fn a_read_stops_at_the_end_of_a_part() {
        let dir = tempfile::tempdir().unwrap();
        let mut parts = two(dir.path());
        let mut buffer = [0; 10];
        assert_eq!(parts.read(&mut buffer).unwrap(), 3);
        assert_eq!(parts.read(&mut buffer).unwrap(), 4);
    }

    #[test]
    fn the_position_moves_from_the_start_the_end_and_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let mut parts = two(dir.path());
        assert_eq!(parts.seek(SeekFrom::Start(2)).unwrap(), 2);
        assert_eq!(parts.seek(SeekFrom::Current(2)).unwrap(), 4);
        let mut buffer = [0; 1];
        parts.read_exact(&mut buffer).unwrap();
        assert_eq!(&buffer, b"e");
        assert_eq!(parts.seek(SeekFrom::End(-1)).unwrap(), 6);
        assert_eq!(parts.seek(SeekFrom::End(5)).unwrap(), 12);
        assert_eq!(parts.read(&mut buffer).unwrap(), 0);
    }

    #[test]
    fn a_position_before_the_start_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut parts = two(dir.path());
        assert!(parts.seek(SeekFrom::End(-8)).is_err());
        assert!(parts.seek(SeekFrom::Current(-1)).is_err());
    }

    #[test]
    fn a_part_that_is_not_there_cannot_be_opened() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Parts::open(&[dir.path().join("none")]).is_err());
    }
}
