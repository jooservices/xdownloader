//! Step `extract`: unpacks archives after the download, also with a password or in several parts.
//!
//! ZIP and 7z are unpacked in the program; the parts of `.7z.001` are read one after the other as one
//! stream. RAR has its own licence, so the program of others `unrar` does it; it is asked for through
//! [`Tools`] and started directly with a list of arguments, never through a shell, with a limit of time.
//! While the user has not agreed to it, a RAR ends with `tool.off`.
//!
//! Nothing leaves the folder: the name of every entry goes through [`safe`], an entry that does not pass
//! is left out and the log says `extract.outside` with its name. Links in archives are not created.
//! At most 100 times the packed size, 100,000 entries and 50 GB are written ([`Limits`]); when a limit
//! is passed, or anything else goes wrong, what this step wrote is removed again.
//!
//! The passwords in the options are references to secrets. They are opened only when the archive needs
//! one, and tried in order. The password of a RAR goes to unrar on its standard input, never on the
//! command line.
//!
//! The files that go on are the files of the folder the archive was unpacked to, in the place of the
//! archive and its parts. The archive stays on the disk unless `delete_after` is set.
//!
//! Failures: `extract.password`, `extract.damaged`, `extract.too_large` (`limit`: `ratio`, `entries` or
//! `bytes`), `extract.outside` (`entry`, for a `to` that leaves the folder), `extract.timeout`
//! (`seconds`), `extract.stopped`, `extract.failed` (`exit`), `extract.not_started` (`reason`),
//! `tool.off` (`name`), `disk.failed`, and `secrets.locked` or `secrets.denied` from the store of passwords.
#![deny(missing_docs)]

mod fault;
mod kind;
mod limits;
mod options;
mod parts;
mod rar;
mod safe;
mod seven;
mod sink;
mod step;
mod zipped;

pub use limits::Limits;
pub use options::ExtractOptions;
pub use safe::safe;
pub use step::{DownloadLog, Extract, Tools};
