//! Feature `capture`: links that come from the browser.
//!
//! The pure rules live in [`domain`], the use cases in [`app`] and the routes in [`http`]. Tables
//! are added by later tickets.
#![deny(missing_docs)]

pub mod app;
pub mod domain;
pub mod http;
