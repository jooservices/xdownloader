//! Feature `media`: finding video and audio links through `yt-dlp`, updated separately.
//!
//! Security note: release signing-key verification is a follow-up; releases are verified against
//! the published `SHA2-256SUMS` checksum only.
#![deny(missing_docs)]

pub mod app;
pub mod domain;
