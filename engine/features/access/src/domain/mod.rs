//! The pure rules: how a password is kept and checked, how a role is read, how long wrong tries
//! make a person wait, and how the first user may be created.

pub mod client;
pub mod password;
pub mod role;
pub mod setup;
pub mod throttle;
