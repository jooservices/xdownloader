//! Windows adapter, still empty.
use crate::{Empty, Os};

pub(crate) fn system() -> Box<dyn Os> {
    Box::new(Empty)
}
