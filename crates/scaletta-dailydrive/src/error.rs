use std::path::PathBuf;

/// Shorthand: a `Result` whose error is this crate's [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// What can go wrong while putting a Daily Drive together.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Anything from the shared crate: Spotify, login, files. `transparent`
    /// shows that error's own message instead of wrapping it in another.
    #[error(transparent)]
    Core(#[from] scaletta_core::Error),

    #[error(
        "Daily Drive is not set up yet: add a [dailydrive] section to {} \
         (config.example.toml shows how)",
        .0.display()
    )]
    NotConfigured(PathBuf),

    #[error("in [dailydrive]: {0}")]
    Config(String),

    #[error(
        "the podcast mode `{mode}` (set for {show}) needs to know which episodes you have \
         finished. Log in with `scaletta auth login`; if you are logged in already, the \
         login is older than this feature, so log in again"
    )]
    PlaybackUnknown { mode: &'static str, show: String },

    #[error(
        "the podcast rotation learns from how much of each episode you have heard, which \
         needs a login that lets Spotify say so. Log in with `scaletta auth login`; if you \
         are logged in already, the login is older than this feature, so log in again"
    )]
    RotationNeedsLogin,

    #[error("nothing to put in the playlist: no episodes and no songs were found")]
    Empty,
}
