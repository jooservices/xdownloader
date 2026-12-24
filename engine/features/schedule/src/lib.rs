//! Feature `schedule`: rules of time and power that decide when downloads may run.
//!
//! [`power`] stops downloads on a low battery. Other rules are added by later tickets.
#![deny(missing_docs)]

pub mod power;
