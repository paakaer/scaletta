//! Daily Drive: a playlist that interleaves podcast episodes with music.
//!
//! This crate holds the decisions (what goes where). It does no network or
//! file access, which keeps it easy to test.

mod mix;
mod pattern;

pub use mix::mix;
pub use pattern::{MixPattern, PatternError, Slot};
