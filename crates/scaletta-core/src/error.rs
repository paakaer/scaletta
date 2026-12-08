use std::path::PathBuf;

/// Shorthand used throughout this crate: a `Result` whose error is [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// Everything that can go wrong in this crate.
///
/// The text after `#[error(...)]` is what the user sees, so it says what to
/// do next wherever there is something to do.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The request got no usable answer: no network, TLS failure, timeout,
    /// or a body that could not be read.
    #[error("could not talk to Spotify: {0}")]
    Http(#[from] ureq::Error),

    /// The Web API answered with an error status.
    #[error("Spotify answered {status}: {message}")]
    Api { status: u16, message: String },

    /// The account service refused a login or token request.
    #[error("Spotify refused the login request ({code}): {description}")]
    Auth { code: String, description: String },

    #[error("not logged in to Spotify; run `scaletta auth login`")]
    NotLoggedIn,

    #[error("the Spotify login has expired or was revoked; run `scaletta auth login`")]
    LoginExpired,

    #[error(
        "this login does not include the permission `{scope}`; \
         run `scaletta auth login` again to grant it"
    )]
    MissingPermission { scope: &'static str },

    #[error("Spotify is rate limiting requests; try again in {retry_after_secs} seconds")]
    RateLimited { retry_after_secs: u64 },

    #[error("configuration problem: {0}")]
    Config(String),

    #[error("the browser login did not complete: {0}")]
    Login(String),

    #[error("could not send the notification through {channel}: {message}")]
    Notify {
        channel: &'static str,
        message: String,
    },

    #[error("{input:?} is not a two-letter country code such as IT")]
    InvalidMarket { input: String },

    #[error("{input:?} is not a Spotify {kind} ID, link or URI")]
    InvalidId { input: String, kind: &'static str },

    #[error("could not {action} {}: {source}", .path.display())]
    File {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("{} is not valid: {message}", .path.display())]
    FileFormat { path: PathBuf, message: String },
}
