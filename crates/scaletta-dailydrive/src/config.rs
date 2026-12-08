use scaletta_core::{Config, EPISODES_LIMIT_MAX, TimeRange, spotify_id};
use serde::Deserialize;

use crate::error::{Error, Result};
use crate::pattern::MixPattern;

/// The `[dailydrive]` table of `config.toml`.
///
/// Only `playlist` is required. `deny_unknown_fields` turns a misspelled
/// key into an error instead of a setting that is silently ignored.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DailyDriveConfig {
    /// The playlist to fill: its ID, share link or URI. Its current
    /// contents are replaced on every run.
    pub playlist: String,

    /// Order of podcast (`P`) and music (`M`) slots.
    #[serde(default)]
    pub pattern: MixPattern,

    /// How many songs the playlist should have.
    #[serde(default = "default_songs")]
    pub songs: usize,

    /// Whether to pick songs at random. When off, they are taken in the
    /// order Spotify returns them.
    #[serde(default = "default_shuffle")]
    pub shuffle: bool,

    /// The shows to take episodes from, in playlist order.
    #[serde(default)]
    pub podcasts: Vec<PodcastConfig>,

    #[serde(default)]
    pub music: MusicConfig,
}

/// One `[[dailydrive.podcasts]]` entry.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PodcastConfig {
    /// The show: its ID, share link or URI.
    pub show: String,

    /// What to call the show in listings. Looked up on Spotify when left out.
    pub name: Option<String>,

    /// How many of the newest episodes to include.
    #[serde(default = "default_episodes")]
    pub episodes: u8,

    /// Put this show's episodes at the very top, before the pattern starts.
    /// Meant for a news briefing.
    #[serde(default)]
    pub pinned: bool,
}

/// The `[dailydrive.music]` table: where songs come from.
///
/// Playlists and top tracks are music the user already knows. Genres bring
/// in music they may not. When genres are given, about half the songs come
/// from each side.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MusicConfig {
    /// How many of the user's most played tracks to choose from. `0` turns
    /// this source off.
    pub top_tracks: usize,

    /// How far back "most played" looks: `short`, `medium` or `long`.
    pub top_tracks_range: TimeRange,

    /// Playlists to take songs from: IDs, share links or URIs.
    pub playlists: Vec<String>,

    /// Genres to search for, for example `indie pop`.
    pub genres: Vec<String>,
}

fn default_songs() -> usize {
    19
}

fn default_shuffle() -> bool {
    true
}

fn default_episodes() -> u8 {
    1
}

/// With `#[serde(default)]` on the struct, a key missing from the file takes
/// its value from here.
impl Default for MusicConfig {
    fn default() -> Self {
        MusicConfig {
            top_tracks: 30,
            top_tracks_range: TimeRange::Short,
            playlists: Vec::new(),
            genres: Vec::new(),
        }
    }
}

impl DailyDriveConfig {
    /// Reads and checks the `[dailydrive]` table.
    pub fn from_config(config: &Config) -> Result<Self> {
        let settings: DailyDriveConfig = config
            .section("dailydrive")?
            .ok_or_else(|| Error::NotConfigured(config.path().to_path_buf()))?;
        settings.check()?;
        Ok(settings)
    }

    /// Catches mistakes the file format cannot express, so they surface
    /// before any request is made rather than halfway through a run.
    fn check(&self) -> Result<()> {
        spotify_id(&self.playlist, "playlist")?;
        for podcast in &self.podcasts {
            spotify_id(&podcast.show, "show")?;
            if !(1..=EPISODES_LIMIT_MAX).contains(&podcast.episodes) {
                return Err(Error::Config(format!(
                    "`episodes` for show {:?} must be between 1 and {EPISODES_LIMIT_MAX}",
                    podcast.show
                )));
            }
        }
        for playlist in &self.music.playlists {
            spotify_id(playlist, "playlist")?;
        }
        if let Some(blank) = self
            .music
            .genres
            .iter()
            .find(|genre| genre.trim().is_empty())
        {
            return Err(Error::Config(format!("{blank:?} is not a genre")));
        }
        if self.podcasts.is_empty() && self.songs == 0 {
            return Err(Error::Config(
                "there are no podcasts and `songs` is 0, so the playlist would be empty"
                    .to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const PLAYLIST: &str = "34nCFkIuIkiFF4W5dJKiTi";
    pub(crate) const SHOW: &str = "6BRSvIBNQnB68GuoXJRCnQ";

    /// Parses the body of a `[dailydrive]` table and checks it.
    pub(crate) fn parse(table: &str) -> Result<DailyDriveConfig> {
        let settings: DailyDriveConfig =
            toml::from_str(table).map_err(|error| Error::Config(error.to_string()))?;
        settings.check()?;
        Ok(settings)
    }

    #[test]
    fn only_the_playlist_is_required() {
        let settings = parse(&format!("playlist = \"{PLAYLIST}\"")).unwrap();

        assert_eq!(settings.pattern.to_string(), "PMMMM");
        assert_eq!(settings.songs, 19);
        assert!(settings.shuffle);
        assert!(settings.podcasts.is_empty());
        assert_eq!(settings.music, MusicConfig::default());
        assert_eq!(settings.music.top_tracks, 30);
    }

    #[test]
    fn reads_a_full_setup() {
        let settings = parse(&format!(
            r#"
            playlist = "https://open.spotify.com/playlist/{PLAYLIST}?si=abc"
            pattern = "PMM"
            songs = 12
            shuffle = false

            [[podcasts]]
            show = "{SHOW}"
            name = "NPR News Now"
            pinned = true

            [[podcasts]]
            show = "spotify:show:{SHOW}"
            episodes = 2

            [music]
            top_tracks = 0
            top_tracks_range = "long"
            playlists = ["{PLAYLIST}"]
            genres = ["indie pop"]
            "#
        ))
        .unwrap();

        assert_eq!(settings.pattern.to_string(), "PMM");
        assert_eq!(settings.songs, 12);
        assert!(!settings.shuffle);
        assert_eq!(settings.podcasts.len(), 2);
        assert_eq!(settings.podcasts[0].name.as_deref(), Some("NPR News Now"));
        assert!(settings.podcasts[0].pinned);
        assert_eq!(settings.podcasts[0].episodes, 1);
        assert_eq!(settings.podcasts[1].episodes, 2);
        assert!(!settings.podcasts[1].pinned);
        assert_eq!(settings.music.top_tracks, 0);
        assert_eq!(settings.music.top_tracks_range, TimeRange::Long);
        assert_eq!(settings.music.genres, ["indie pop"]);
    }

    #[test]
    fn mistakes_are_reported_before_anything_runs() {
        let cases = [
            ("songs = 5", "playlist"),
            ("playlist = \"not/an/id\"", "playlist ID"),
            (
                &format!("playlist = \"{PLAYLIST}\"\npatern = \"PM\""),
                "patern",
            ),
            (
                &format!("playlist = \"{PLAYLIST}\"\npattern = \"PXM\""),
                "only P and M",
            ),
            (
                &format!(
                    "playlist = \"{PLAYLIST}\"\n[[podcasts]]\nshow = \"{SHOW}\"\nepisodes = 0"
                ),
                "between 1 and 50",
            ),
            (
                &format!(
                    "playlist = \"{PLAYLIST}\"\n[[podcasts]]\nshow = \"spotify:playlist:{PLAYLIST}\""
                ),
                "show ID",
            ),
            (
                &format!("playlist = \"{PLAYLIST}\"\n[music]\ntop_tracks_range = \"forever\""),
                "short, medium, long",
            ),
            (
                &format!("playlist = \"{PLAYLIST}\"\n[music]\ngenres = [\" \"]"),
                "not a genre",
            ),
            (
                &format!("playlist = \"{PLAYLIST}\"\nsongs = 0"),
                "would be empty",
            ),
        ];
        for (table, expected) in cases {
            let message = parse(table).unwrap_err().to_string();
            assert!(message.contains(expected), "{table:?} gave: {message}");
        }
    }
}
