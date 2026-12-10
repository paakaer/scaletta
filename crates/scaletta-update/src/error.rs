use std::path::PathBuf;

/// Shorthand: a `Result` whose error is this crate's [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// Everything that can go wrong while updating. The text is what the user
/// sees, so it says what to do next where there is something to do.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No answer at all: no network, TLS failure, timeout.
    #[error("could not reach GitHub: {0}")]
    Http(#[from] ureq::Error),

    #[error("GitHub answered {status} for {what}")]
    Status { status: u16, what: String },

    #[error("GitHub is limiting requests from this address; try again in an hour")]
    RateLimited,

    #[error("scaletta has no releases on GitHub yet")]
    NoRelease,

    #[error("GitHub's answer could not be read: {0}")]
    Format(String),

    #[error("{0:?} is not a version like 1.2.3")]
    BadVersion(String),

    #[error(
        "release {tag} has no download for this machine ({target}); \
         build it yourself as the README describes"
    )]
    NoAsset { tag: String, target: String },

    #[error(
        "there is no ready-made scaletta for this machine; build it yourself as the README describes"
    )]
    UnsupportedMachine,

    #[error(
        "the download does not match its checksum, so it was not installed \
         (expected {expected}, got {actual}); try again later"
    )]
    ChecksumMismatch { expected: String, actual: String },

    #[error("the download does not contain the scaletta program")]
    NotInArchive,

    #[error(
        "no permission to replace {}; run `sudo scaletta update`",
        .path.display()
    )]
    NoPermission { path: PathBuf },

    #[error("the new program did not start properly, so it was not installed: {0}")]
    BrokenDownload(String),

    #[error("could not {action} {}: {source}", .path.display())]
    File {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("could not read the download: {0}")]
    Io(#[from] std::io::Error),
}
