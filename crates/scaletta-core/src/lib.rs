//! Shared building blocks for every scaletta feature: the data model,
//! configuration, the Spotify login and the Spotify API client.
//!
//! How the pieces fit together:
//!
//! 1. [`Config::load`] reads which Spotify developer app to act as.
//! 2. [`login`] sends the user through the browser once and returns a
//!    [`UserToken`], which a [`TokenStore`] keeps on disk.
//! 3. [`SpotifyClient`] makes the API requests, renewing the token as needed.

mod auth;
mod client;
mod config;
mod error;
mod files;
mod http;
mod id;
mod login;
mod model;
mod notify;
mod time;
mod token;

pub use auth::{
    ACCOUNTS_URL, Authenticator, SCOPE_LIBRARY, SCOPE_PLAYBACK_POSITION, SCOPE_RECENTLY_PLAYED,
    SCOPES, USED_SCOPES,
};
pub use client::{
    API_URL, EPISODES_LIMIT_MAX, RECENTLY_PLAYED_MAX, SEARCH_LIMIT_MAX, SpotifyClient,
};
pub use config::{
    Config, DEFAULT_REDIRECT_URI, ENV_CLIENT_ID, ENV_CLIENT_SECRET, ENV_DIR, Paths, SpotifyConfig,
    load_section, parse_market,
};
pub use error::{Error, Result};
pub use files::write_atomic;
pub use id::spotify_id;
pub use login::login;
pub use model::{Episode, Item, Play, Playlist, Show, TimeRange, Track};
pub use notify::{Notifier, NotifyConfig, TelegramConfig};
pub use time::{
    DAY_MS, YearMonth, civil_from_days, days_from_civil, format_utc, month_start_ms,
    parse_date_days, parse_timestamp_ms,
};
pub use token::{AppToken, LOGIN_LIFETIME_SECS, TokenStore, UserToken, unix_now};
