//! Daily Drive: a playlist that interleaves podcast episodes with music.
//!
//! The steps of a run, each in its own module:
//!
//! 1. [`DailyDriveConfig`] is the user's `[dailydrive]` settings.
//! 2. [`plan`] asks a [`Source`] (Spotify) for episodes and songs,
//! 3. [`select_music`] chooses the songs,
//! 4. and [`mix`] decides the order, giving a [`Plan`].
//!
//! With a `[dailydrive.rotation]` table, [`rotate`] also picks among the
//! podcasts the user follows, learning from how much of each they hear.
//!
//! Between full runs, [`refresh_podcasts`] swaps in newer episodes and keeps
//! the songs, using the [`State`] the last run left in a [`StateStore`].
//!
//! Nothing here writes to Spotify. The command-line program takes the plan
//! and updates the playlist.

mod config;
mod error;
mod mix;
mod pattern;
mod plan;
mod rotation;
mod select;
mod source;
mod state;
mod usage;

pub use config::{
    AlternateConfig, DailyDriveConfig, EpisodeMode, MusicConfig, PodcastConfig, RotationConfig,
    SharesConfig,
};
pub use error::{Error, Result};
pub use mix::mix;
pub use pattern::{MixPattern, PatternError, Slot};
pub use plan::{Plan, Refresh, plan, refresh_podcasts};
pub use rotation::{Layout, Rotation, RotationState, ShowMemory, Tier, rotate, tier_letter};
pub use select::{Pools, apportion, select_music};
pub use source::Source;
pub use state::{State, StateStore};
pub use usage::{DriveUse, adjust, capacity, measure};

/// The random number generator used for shuffling, re-exported so callers
/// do not need their own dependency on it.
pub use fastrand::Rng;
