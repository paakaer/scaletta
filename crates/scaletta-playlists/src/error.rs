use std::path::PathBuf;

/// Shorthand: a `Result` whose error is this crate's [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Anything from the shared crate: Spotify, login, files.
    #[error(transparent)]
    Core(#[from] scaletta_core::Error),

    #[error(
        "{feature} is not set up yet: add a [{section}] section to {} \
         (config.example.toml shows how)",
        .path.display()
    )]
    NotConfigured {
        feature: &'static str,
        section: &'static str,
        path: PathBuf,
    },

    #[error("in [{section}]: {message}")]
    Config {
        section: &'static str,
        message: String,
    },
}
