//! 7z, unpacked in the program; the parts are read as one stream.
use crate::fault::Fault;
use crate::parts::Parts;
use crate::sink::Sink;
use sevenz_rust2::{ArchiveEntry, ArchiveReader, Error, Password};
use std::io::BufReader;
use std::path::PathBuf;

/// The attribute bit that says the high half holds a Unix mode.
const UNIX_MODE: u32 = 0x8000;
/// The attribute bit of a reparse point, which is how Windows makes a link.
const REPARSE: u32 = 0x400;
const UNIX_TYPE: u32 = 0o170_000;
const UNIX_LINK: u32 = 0o120_000;

/// Writes the entries of the 7z that lies in `parts`; `password` opens the encrypted ones.
pub(crate) fn unpack(
    parts: &[PathBuf],
    password: Option<&str>,
    sink: &mut Sink,
) -> Result<(), Fault> {
    let source = BufReader::new(Parts::open(parts).map_err(|_| Fault::Disk)?);
    let password = password.map_or_else(Password::empty, Password::new);
    let mut reader = ArchiveReader::new(source, password).map_err(fault)?;
    let mut failed = None;
    let ended = reader.for_each_entries(|entry, data| {
        if entry.is_anti_item() || is_link(entry) {
            return Ok(true);
        }
        sink.put(entry.name(), entry.is_directory(), data)
            .map(|()| true)
            .map_err(|fault| {
                failed = Some(fault);
                Error::Other("entry refused".into())
            })
    });
    match (failed, ended) {
        (Some(fault), _) => Err(fault),
        (None, ended) => ended.map_err(fault),
    }
}

/// A link: never created.
fn is_link(entry: &ArchiveEntry) -> bool {
    let attributes = entry.windows_attributes();
    let unix = attributes & UNIX_MODE != 0 && (attributes >> 16) & UNIX_TYPE == UNIX_LINK;
    unix || attributes & REPARSE != 0
}

fn fault(error: Error) -> Fault {
    match error {
        Error::PasswordRequired | Error::MaybeBadPassword(_) => Fault::Password,
        _ => Fault::Damaged,
    }
}
