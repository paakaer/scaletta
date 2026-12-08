//! The monthly time capsule: a month's most played tracks, saved to a
//! playlist of their own so that a year later they can be found again.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use scaletta_core::{Config, YearMonth, write_atomic};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

const SECTION: &str = "capsule";

/// Where the month goes in a playlist name.
const MONTH_PLACEHOLDER: &str = "{month}";

/// The `[capsule]` table of `config.toml`. Every setting has a default, so
/// the table can be left out entirely.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CapsuleConfig {
    /// How many of the month's most played tracks to save.
    pub songs: usize,

    /// What to call each month's playlist. `{month}` is replaced by the
    /// month, written like `2026-11`.
    pub name: String,

    /// Whether the playlists are visible on the user's profile.
    pub public: bool,
}

impl Default for CapsuleConfig {
    fn default() -> Self {
        CapsuleConfig {
            songs: 30,
            name: format!("Top tracks {MONTH_PLACEHOLDER}"),
            public: false,
        }
    }
}

impl CapsuleConfig {
    /// Reads and checks the `[capsule]` table, or returns the defaults when
    /// there is none.
    pub fn from_config(config: &Config) -> Result<Self> {
        let settings: CapsuleConfig = config.section(SECTION)?.unwrap_or_default();
        settings.check()?;
        Ok(settings)
    }

    fn check(&self) -> Result<()> {
        let invalid = |message: &str| Error::Config {
            section: SECTION,
            message: message.to_string(),
        };

        if !(1..=100).contains(&self.songs) {
            return Err(invalid("`songs` must be between 1 and 100"));
        }
        if !self.name.contains(MONTH_PLACEHOLDER) {
            return Err(invalid(
                "`name` must contain {month}, or every month's playlist would get the same name",
            ));
        }
        Ok(())
    }

    /// The name of the playlist for `month`.
    pub fn playlist_name(&self, month: YearMonth) -> String {
        self.name.replace(MONTH_PLACEHOLDER, &month.to_string())
    }
}

/// Which playlist holds which month's capsule.
///
/// Spotify lets several playlists share a name, so the name cannot tell
/// whether a month already has its playlist. This record can: running the
/// capsule twice for one month updates the playlist made the first time.
///
/// `transparent` makes the saved file the map itself:
/// `{"2026-11": "<playlist id>"}`. A `BTreeMap` keeps the months in order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Capsules {
    playlists: BTreeMap<String, String>,
}

impl Capsules {
    /// The ID of the playlist made for `month`, if one was.
    pub fn playlist_for(&self, month: YearMonth) -> Option<&str> {
        self.playlists.get(&month.to_string()).map(String::as_str)
    }

    pub fn remember(&mut self, month: YearMonth, playlist_id: String) {
        self.playlists.insert(month.to_string(), playlist_id);
    }
}

/// The file the record of capsules is kept in.
#[derive(Debug, Clone)]
pub struct CapsuleStore {
    path: PathBuf,
}

impl CapsuleStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        CapsuleStore { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The record so far. No file yet means no capsules yet.
    pub fn load(&self) -> Result<Capsules> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Capsules::default()),
            Err(source) => {
                return Err(scaletta_core::Error::File {
                    action: "read",
                    path: self.path.clone(),
                    source,
                }
                .into());
            }
        };
        let capsules =
            serde_json::from_str(&text).map_err(|error| scaletta_core::Error::FileFormat {
                path: self.path.clone(),
                message: error.to_string(),
            })?;
        Ok(capsules)
    }

    pub fn save(&self, capsules: &Capsules) -> Result<()> {
        let json = serde_json::to_string_pretty(capsules).map_err(|error| {
            scaletta_core::Error::FileFormat {
                path: self.path.clone(),
                message: error.to_string(),
            }
        })?;
        write_atomic(&self.path, json.as_bytes(), false).map_err(|source| {
            scaletta_core::Error::File {
                action: "write",
                path: self.path.clone(),
                source,
            }
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER: YearMonth = YearMonth {
        year: 2026,
        month: 11,
    };

    fn parse(table: &str) -> Result<CapsuleConfig> {
        let settings: CapsuleConfig = toml::from_str(table).map_err(|error| Error::Config {
            section: SECTION,
            message: error.to_string(),
        })?;
        settings.check()?;
        Ok(settings)
    }

    #[test]
    fn works_without_any_settings() {
        let settings = parse("").unwrap();
        assert_eq!(settings, CapsuleConfig::default());
        assert_eq!(settings.songs, 30);
        assert!(!settings.public);
        assert_eq!(settings.playlist_name(NOVEMBER), "Top tracks 2026-11");
    }

    #[test]
    fn the_name_can_be_chosen() {
        let settings = parse("name = \"{month} on repeat\"\nsongs = 50\npublic = true").unwrap();
        assert_eq!(settings.playlist_name(NOVEMBER), "2026-11 on repeat");
        assert_eq!(settings.songs, 50);
        assert!(settings.public);
    }

    #[test]
    fn mistakes_in_the_settings_are_reported() {
        for (table, expected) in [
            ("name = \"My top tracks\"", "must contain {month}"),
            ("songs = 0", "between 1 and 100"),
            ("songs = 101", "between 1 and 100"),
            ("sonsg = 5", "sonsg"),
        ] {
            let message = parse(table).unwrap_err().to_string();
            assert!(message.contains(expected), "{table:?} gave: {message}");
        }
    }

    #[test]
    fn remembers_which_playlist_belongs_to_which_month() {
        let mut capsules = Capsules::default();
        assert_eq!(capsules.playlist_for(NOVEMBER), None);

        capsules.remember(NOVEMBER, "playlist-a".to_string());
        assert_eq!(capsules.playlist_for(NOVEMBER), Some("playlist-a"));
        assert_eq!(capsules.playlist_for(NOVEMBER.previous()), None);
    }

    #[test]
    fn the_record_is_saved_as_a_plain_map_and_read_back() {
        let folder = tempfile::tempdir().unwrap();
        let store = CapsuleStore::new(folder.path().join("capsules.json"));
        assert_eq!(store.load().unwrap(), Capsules::default());

        let mut capsules = Capsules::default();
        capsules.remember(NOVEMBER, "playlist-a".to_string());
        capsules.remember(NOVEMBER.previous(), "playlist-b".to_string());
        store.save(&capsules).unwrap();

        assert_eq!(store.load().unwrap(), capsules);
        let text = fs::read_to_string(store.path()).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            saved,
            serde_json::json!({ "2026-10": "playlist-b", "2026-11": "playlist-a" })
        );
    }

    #[test]
    fn a_damaged_record_is_reported() {
        let folder = tempfile::tempdir().unwrap();
        let store = CapsuleStore::new(folder.path().join("capsules.json"));
        fs::write(store.path(), "[1, 2").unwrap();

        let message = store.load().unwrap_err().to_string();
        assert!(message.contains("capsules.json"), "{message}");
    }
}
