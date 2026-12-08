//! Shared building blocks for every scaletta feature.
//!
//! Today this is only the data model. The Spotify login and API client will
//! live here too, so that each feature crate can reuse them.

mod model;

pub use model::{Episode, Item, Track};
