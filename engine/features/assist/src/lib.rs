//! Feature `assist`: asks a local or remote AI for help. The app works without it.
//!
//! It stays off until its setting `enabled` is true. A text is shown and sent only after the
//! private names in it are replaced. [`http::routes`] is `POST /ai-previews`: it shows that text
//! and sends nothing.
#![deny(missing_docs)]

pub mod app;
pub mod domain;
pub mod http;
pub mod providers;

pub use app::{Assist, Brief, Drafts, ask, preview, switched_on};
pub use domain::hide::{Hidden, KnownNames, hide_for_ai, put_back};
pub use http::routes;
