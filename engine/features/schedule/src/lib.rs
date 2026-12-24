//! Feature `schedule`: rules of time and power that decide when downloads may run.
//!
//! [`power`] stops downloads on a low battery; [`quota`] holds them when the data of a period is used up.
//! Other rules are added by later tickets.
#![deny(missing_docs)]

pub mod power;
pub mod quota;
pub mod when_done;
