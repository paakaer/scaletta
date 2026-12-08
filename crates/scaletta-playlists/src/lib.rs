//! Small playlist builders. Each one is a module with its own settings.
//!
//! - [`rediscover`]: all-time favourites the user has stopped playing.
//! - [`capsule`]: each month's most played tracks, kept in a playlist of
//!   their own.
//!
//! As with Daily Drive, nothing here talks to Spotify. The modules decide
//! what belongs in a playlist; the command-line program fetches the tracks
//! and writes the result.

pub mod capsule;
mod error;
pub mod rediscover;

pub use error::{Error, Result};

/// The random number generator used for shuffling, re-exported so callers
/// do not need their own dependency on it.
pub use fastrand::Rng;
