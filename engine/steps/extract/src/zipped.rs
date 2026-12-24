//! ZIP, unpacked in the program.
use crate::fault::Fault;
use crate::sink::Sink;
use std::fs::File;
use std::path::Path;
use zip::result::ZipError;
use zip::{ZipArchive, read::ZipFile};

/// Writes the entries of the ZIP at `path`; `password` opens the encrypted ones.
pub(crate) fn unpack(path: &Path, password: Option<&str>, sink: &mut Sink) -> Result<(), Fault> {
    let file = File::open(path).map_err(|_| Fault::Disk)?;
    let mut archive = ZipArchive::new(file).map_err(|_| Fault::Damaged)?;
    for index in 0..archive.len() {
        let mut entry = open(&mut archive, index, password)?;
        if entry.is_symlink() {
            continue;
        }
        let name = String::from_utf8_lossy(entry.name_raw()).into_owned();
        sink.put(&name, entry.is_dir(), &mut entry)?;
    }
    Ok(())
}

fn open<'a>(
    archive: &'a mut ZipArchive<File>,
    index: usize,
    password: Option<&str>,
) -> Result<ZipFile<'a, File>, Fault> {
    let opened = match password {
        Some(password) => archive.by_index_decrypt(index, password.as_bytes()),
        None => archive.by_index(index),
    };
    opened.map_err(fault)
}

fn fault(error: ZipError) -> Fault {
    match error {
        ZipError::InvalidPassword => Fault::Password,
        ZipError::UnsupportedArchive(why) if why == ZipError::PASSWORD_REQUIRED => Fault::Password,
        _ => Fault::Damaged,
    }
}
