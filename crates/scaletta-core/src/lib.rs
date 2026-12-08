//! Shared building blocks for every scaletta feature: the data model,
//! configuration and the storage of the Spotify login.

mod config;
mod error;
mod model;
mod token;

pub use config::{
    Config, DEFAULT_REDIRECT_URI, ENV_CLIENT_ID, ENV_CLIENT_SECRET, ENV_DIR, Paths, SpotifyConfig,
    parse_market,
};
pub use error::{Error, Result};
pub use model::{Episode, Item, Track};
pub use token::{AppToken, LOGIN_LIFETIME_SECS, TokenStore, UserToken, unix_now};
