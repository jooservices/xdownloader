//! Asks the assistant, or shows the text that would be sent.
mod gate;

pub use gate::{Assist, Brief, Drafts, Preview, ask, preview, switched_on};
