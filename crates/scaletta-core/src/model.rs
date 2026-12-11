use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// A song, identified by its Spotify URI (`spotify:track:<id>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub uri: String,
    pub name: String,
    pub artists: Vec<String>,
    /// The code of the recording itself (ISRC), when Spotify gives one. The
    /// same recording can appear as several tracks, on a single and on an
    /// album for example; they share this code. Left out of saved files
    /// when absent, and read as absent from files saved before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isrc: Option<String>,
}

/// A podcast episode, identified by its Spotify URI (`spotify:episode:<id>`).
///
/// `Default` gives an empty episode, so code that only cares about a few
/// fields can write `Episode { uri, ..Episode::default() }`. Fields added
/// after Daily Drive started saving episodes are read as their default from
/// older files.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Episode {
    pub uri: String,
    pub name: String,
    /// Name of the podcast the episode belongs to.
    pub show: String,
    /// Whether the user has listened to it to the end. Spotify only says so
    /// for a logged-in user who granted the playback position permission;
    /// otherwise this is `false`.
    pub finished: bool,
    /// How long the episode is. `0` when Spotify did not say.
    #[serde(default)]
    pub duration_ms: u64,
    /// The day it came out, in days since 1970, when Spotify said.
    #[serde(default)]
    pub released_day: Option<i64>,
    /// How far into the episode the user got, under the same conditions as
    /// `finished`. Spotify often puts this back to `0` once an episode is
    /// finished, so read the two together.
    #[serde(default)]
    pub resume_position_ms: u64,
}

/// One time a track was played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Play {
    /// When it was played, as Spotify writes it: `2026-12-08T19:04:11.123Z`.
    pub played_at: String,
    pub track: Track,
    /// The album the track is on, when Spotify says.
    pub album: Option<String>,
    /// How long the track is. Spotify does not say how much of it was heard.
    pub duration_ms: u64,
    /// What it was played from, such as `spotify:playlist:<id>`, when
    /// Spotify says.
    pub context_uri: Option<String>,
}

/// A playlist, as much of it as scaletta needs to know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Playlist {
    /// The part of the Spotify link after `/playlist/`.
    pub id: String,
    pub name: String,
}

/// A podcast.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Show {
    /// The part of the Spotify link after `/show/`.
    pub id: String,
    pub name: String,
    /// Who makes it, for example `Will Media`. Empty when not known.
    pub publisher: String,
    /// The languages it is in, as Spotify writes them: `it`, `en-US`.
    pub languages: Vec<String>,
}

/// How far back Spotify looks when it ranks what the user plays most.
///
/// In a settings file it is written as text (`"short"`); serde reads the
/// text and hands it to `TryFrom<String>` below.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(try_from = "String")]
pub enum TimeRange {
    /// About the last four weeks.
    #[default]
    Short,
    /// About the last six months.
    Medium,
    /// About the last year.
    Long,
}

impl TimeRange {
    /// The spelling the Spotify API expects.
    pub fn as_api_str(self) -> &'static str {
        match self {
            TimeRange::Short => "short_term",
            TimeRange::Medium => "medium_term",
            TimeRange::Long => "long_term",
        }
    }
}

impl fmt::Display for TimeRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TimeRange::Short => "short",
            TimeRange::Medium => "medium",
            TimeRange::Long => "long",
        })
    }
}

impl FromStr for TimeRange {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.trim().to_ascii_lowercase().as_str() {
            "short" | "short_term" => Ok(TimeRange::Short),
            "medium" | "medium_term" => Ok(TimeRange::Medium),
            "long" | "long_term" => Ok(TimeRange::Long),
            other => Err(format!("{other:?} is not one of short, medium, long")),
        }
    }
}

impl TryFrom<String> for TimeRange {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

/// Anything that can sit in a playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Track(Track),
    Episode(Episode),
}

impl Item {
    /// The Spotify URI, which is what the playlist endpoints take.
    pub fn uri(&self) -> &str {
        match self {
            Item::Track(track) => &track.uri,
            Item::Episode(episode) => &episode.uri,
        }
    }
}

impl From<Track> for Item {
    fn from(track: Track) -> Self {
        Item::Track(track)
    }
}

impl From<Episode> for Item {
    fn from(episode: Episode) -> Self {
        Item::Episode(episode)
    }
}

impl fmt::Display for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Item::Track(track) if track.artists.is_empty() => write!(f, "{}", track.name),
            Item::Track(track) => write!(f, "{} — {}", track.name, track.artists.join(", ")),
            Item::Episode(episode) => write!(f, "[{}] {}", episode.show, episode.name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(artists: &[&str]) -> Item {
        Item::Track(Track {
            uri: "spotify:track:1".to_string(),
            name: "Song".to_string(),
            artists: artists.iter().map(|a| a.to_string()).collect(),
            isrc: None,
        })
    }

    #[test]
    fn track_is_shown_with_its_artists() {
        assert_eq!(track(&["A", "B"]).to_string(), "Song — A, B");
        assert_eq!(track(&[]).to_string(), "Song");
    }

    #[test]
    fn time_range_reads_short_and_api_spellings() {
        assert_eq!("medium".parse(), Ok(TimeRange::Medium));
        assert_eq!("Long_Term".parse(), Ok(TimeRange::Long));
        assert_eq!(TimeRange::default().as_api_str(), "short_term");
        assert_eq!(TimeRange::Long.to_string(), "long");
        assert!("forever".parse::<TimeRange>().is_err());
    }

    #[test]
    fn episode_is_shown_with_its_show() {
        let episode = Item::Episode(Episode {
            uri: "spotify:episode:1".to_string(),
            name: "Morning news".to_string(),
            show: "Daily Brief".to_string(),
            ..Episode::default()
        });
        assert_eq!(episode.to_string(), "[Daily Brief] Morning news");
        assert_eq!(episode.uri(), "spotify:episode:1");
    }
}
