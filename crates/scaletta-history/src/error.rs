use std::path::PathBuf;

/// Shorthand: a `Result` whose error is this crate's [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// What can go wrong with the listening history.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Anything from the shared crate: Spotify, login, files.
    #[error(transparent)]
    Core(#[from] scaletta_core::Error),

    #[error("could not open the listening history in {}: {source}", .path.display())]
    Open {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },

    /// A query or an insert failed. `#[from]` lets `?` convert the
    /// database library's error into this one.
    #[error("the listening history could not be read or written: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("Spotify sent a play with a time that cannot be read: {0:?}")]
    BadTimestamp(String),

    #[error("{0:?} is not a month; write it as a year and month, for example 2026-12")]
    BadMonth(String),

    #[error("{0:?} is not a year; write four digits, for example 2026")]
    BadYear(String),
}
