//! Listening history.
//!
//! Spotify shows only the last 50 tracks a user played. Asking for them on
//! a schedule and keeping every answer builds a complete history, which
//! this crate stores in an SQLite file and reports on.
//!
//! - [`Store`] is the file: [`Store::record`] adds plays, and the other
//!   methods answer questions about them.
//! - [`Period`] says which stretch of time a question is about.
//!
//! Fetching the plays from Spotify is `SpotifyClient::recently_played` in
//! the core crate; the command-line program connects the two.

mod error;
mod period;
mod store;
mod time;

pub use error::{Error, Result};
pub use period::Period;
pub use store::{Ranked, Store, StoredPlay, Summary};
pub use time::parse_timestamp_ms;
