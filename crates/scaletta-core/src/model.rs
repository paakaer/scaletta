use std::fmt;

/// A song, identified by its Spotify URI (`spotify:track:<id>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub uri: String,
    pub name: String,
    pub artists: Vec<String>,
}

/// A podcast episode, identified by its Spotify URI (`spotify:episode:<id>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Episode {
    pub uri: String,
    pub name: String,
    /// Name of the podcast the episode belongs to.
    pub show: String,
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
        })
    }

    #[test]
    fn track_is_shown_with_its_artists() {
        assert_eq!(track(&["A", "B"]).to_string(), "Song — A, B");
        assert_eq!(track(&[]).to_string(), "Song");
    }

    #[test]
    fn episode_is_shown_with_its_show() {
        let episode = Item::Episode(Episode {
            uri: "spotify:episode:1".to_string(),
            name: "Morning news".to_string(),
            show: "Daily Brief".to_string(),
        });
        assert_eq!(episode.to_string(), "[Daily Brief] Morning news");
        assert_eq!(episode.uri(), "spotify:episode:1");
    }
}
