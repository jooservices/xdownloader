//! The log layer of tracing: every event goes through `hide::text` before it is written.
//!
//! The runtime puts [`layer`] into its subscriber. The text of a whole event is hidden after
//! formatting, so the message, every field, `?`-formatted values and field names that give
//! away a secret (`cookie = ...`) are all covered, and no developer has to remember it.

use std::io::{self, Write};

use tracing::Subscriber;
use tracing_subscriber::Layer;
use tracing_subscriber::fmt::{self, MakeWriter};
use tracing_subscriber::registry::LookupSpan;

use crate::hide;

/// Collects what is written and hands it, hidden, to the target when it is flushed or dropped.
///
/// A secret that arrives in two writes is still found, because the text is hidden as a whole.
pub struct HideWriter<W: Write> {
    target: W,
    pending: Vec<u8>,
}

impl<W: Write> HideWriter<W> {
    pub fn new(target: W) -> Self {
        Self {
            target,
            pending: Vec::new(),
        }
    }

    fn emit(&mut self) -> io::Result<()> {
        let pending = std::mem::take(&mut self.pending);
        let hidden = hide::text(&String::from_utf8_lossy(&pending));
        self.target.write_all(hidden.as_bytes())?;
        self.target.flush()
    }
}

impl<W: Write> Write for HideWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.emit()
    }
}

impl<W: Write> Drop for HideWriter<W> {
    fn drop(&mut self) {
        // A log line that cannot be written must never bring the program down.
        self.emit().ok();
    }
}

/// Makes a [`HideWriter`] around every writer of the wrapped maker.
pub struct HideMakeWriter<M>(M);

impl<'a, M: MakeWriter<'a>> MakeWriter<'a> for HideMakeWriter<M> {
    type Writer = HideWriter<M::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        HideWriter::new(self.0.make_writer())
    }
}

/// A formatting layer that writes plain text lines to `make_writer`, with private data hidden.
pub fn layer<S, M>(make_writer: M) -> impl Layer<S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    M: for<'a> MakeWriter<'a> + 'static,
{
    fmt::layer()
        .with_ansi(false)
        .with_writer(HideMakeWriter(make_writer))
}
