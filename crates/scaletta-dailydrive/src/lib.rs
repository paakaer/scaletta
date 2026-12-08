//! Daily Drive: a playlist that interleaves podcast episodes with music.
//!
//! The steps of a run, each in its own module:
//!
//! 1. [`DailyDriveConfig`] is the user's `[dailydrive]` settings.
//! 2. [`plan`] asks a [`Source`] (Spotify) for episodes and songs,
//! 3. [`select_music`] chooses the songs,
//! 4. and [`mix`] decides the order, giving a [`Plan`].
//!
//! Nothing here writes to Spotify or to disk. The command-line program
//! takes the plan and updates the playlist.

mod config;
mod error;
mod mix;
mod pattern;
mod plan;
mod select;
mod source;

pub use config::{DailyDriveConfig, MusicConfig, PodcastConfig};
pub use error::{Error, Result};
pub use mix::mix;
pub use pattern::{MixPattern, PatternError, Slot};
pub use plan::{Plan, plan};
pub use select::select_music;
pub use source::Source;

/// The random number generator used for shuffling, re-exported so callers
/// do not need their own dependency on it.
pub use fastrand::Rng;
