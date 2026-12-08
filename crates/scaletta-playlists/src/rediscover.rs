//! Forgotten favourites: tracks among the user's all-time most played that
//! they are not playing any more.

use std::collections::HashSet;

use fastrand::Rng;
use scaletta_core::{Config, TimeRange, Track, spotify_id};
use serde::Deserialize;

use crate::error::{Error, Result};

/// How many top tracks to fetch for each side of the comparison.
pub const POOL: usize = 100;

const SECTION: &str = "rediscover";

/// The `[rediscover]` table of `config.toml`. Only `playlist` is required.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RediscoverConfig {
    /// The playlist to fill: its ID, share link or URI. Its current
    /// contents are replaced on every run.
    pub playlist: String,

    /// How many songs the playlist should have.
    #[serde(default = "default_songs")]
    pub songs: usize,

    /// A favourite counts as forgotten when it is missing from the user's
    /// top tracks of this range: `short` (about 4 weeks) or `medium` (about
    /// 6 months).
    #[serde(default = "default_missing_from")]
    pub missing_from: TimeRange,

    /// With a listening history on record, also leave out anything played
    /// in the last this many days. `0` turns this off.
    #[serde(default = "default_quiet_days")]
    pub quiet_days: u32,

    /// Pick among the forgotten favourites at random. When off, the ones
    /// that rank highest all-time are taken.
    #[serde(default = "default_shuffle")]
    pub shuffle: bool,
}

fn default_songs() -> usize {
    30
}

fn default_missing_from() -> TimeRange {
    TimeRange::Medium
}

fn default_quiet_days() -> u32 {
    90
}

fn default_shuffle() -> bool {
    true
}

impl RediscoverConfig {
    /// Reads and checks the `[rediscover]` table.
    pub fn from_config(config: &Config) -> Result<Self> {
        let settings: RediscoverConfig =
            config
                .section(SECTION)?
                .ok_or_else(|| Error::NotConfigured {
                    feature: "Rediscover",
                    section: SECTION,
                    path: config.path().to_path_buf(),
                })?;
        settings.check()?;
        Ok(settings)
    }

    fn check(&self) -> Result<()> {
        let invalid = |message: &str| Error::Config {
            section: SECTION,
            message: message.to_string(),
        };

        spotify_id(&self.playlist, "playlist")?;
        if self.songs == 0 {
            return Err(invalid("`songs` is 0, so the playlist would be empty"));
        }
        if self.missing_from == TimeRange::Long {
            return Err(invalid(
                "`missing_from` must be \"short\" or \"medium\"; the all-time favourites \
                 are what gets compared against it",
            ));
        }
        Ok(())
    }
}

/// Chooses the forgotten favourites.
///
/// `all_time` is the user's all-time top tracks, best first. A track is
/// left out when it is also among `current` (what they play these days), or
/// when the listening history shows it in `played_lately`. Up to `songs` of
/// what remains are returned: a random selection when `shuffle` is set,
/// otherwise the highest ranked.
pub fn forgotten(
    all_time: Vec<Track>,
    current: &[Track],
    played_lately: &HashSet<String>,
    songs: usize,
    shuffle: bool,
    rng: &mut Rng,
) -> Vec<Track> {
    let current: HashSet<&str> = current.iter().map(|track| track.uri.as_str()).collect();
    let mut seen = HashSet::new();

    let mut forgotten: Vec<Track> = all_time
        .into_iter()
        .filter(|track| !current.contains(track.uri.as_str()))
        .filter(|track| !played_lately.contains(&track.uri))
        // Keep each track once, should Spotify list one twice.
        .filter(|track| seen.insert(track.uri.clone()))
        .collect();

    if shuffle {
        rng.shuffle(&mut forgotten);
    }
    forgotten.truncate(songs);
    forgotten
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYLIST: &str = "34nCFkIuIkiFF4W5dJKiTi";

    fn parse(table: &str) -> Result<RediscoverConfig> {
        let settings: RediscoverConfig = toml::from_str(table).map_err(|error| Error::Config {
            section: SECTION,
            message: error.to_string(),
        })?;
        settings.check()?;
        Ok(settings)
    }

    fn tracks(names: &[&str]) -> Vec<Track> {
        names
            .iter()
            .map(|name| Track {
                uri: name.to_string(),
                name: format!("Song {name}"),
                artists: vec![],
                isrc: None,
            })
            .collect()
    }

    fn uris(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|track| track.uri.as_str()).collect()
    }

    fn set(names: &[&str]) -> HashSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    /// Selection without shuffling, where the outcome is fully predictable.
    fn in_order(all_time: &[&str], current: &[&str], lately: &[&str], songs: usize) -> Vec<Track> {
        forgotten(
            tracks(all_time),
            &tracks(current),
            &set(lately),
            songs,
            false,
            &mut Rng::with_seed(1),
        )
    }

    #[test]
    fn only_the_playlist_is_required() {
        let settings = parse(&format!("playlist = \"{PLAYLIST}\"")).unwrap();
        assert_eq!(settings.songs, 30);
        assert_eq!(settings.missing_from, TimeRange::Medium);
        assert_eq!(settings.quiet_days, 90);
        assert!(settings.shuffle);
    }

    #[test]
    fn mistakes_in_the_settings_are_reported() {
        let cases = [
            ("songs = 5", "playlist"),
            ("playlist = \"not/an/id\"", "playlist ID"),
            (
                &format!("playlist = \"{PLAYLIST}\"\nsongs = 0"),
                "would be empty",
            ),
            (
                &format!("playlist = \"{PLAYLIST}\"\nmissing_from = \"long\""),
                "\"short\" or \"medium\"",
            ),
            (
                &format!("playlist = \"{PLAYLIST}\"\nquite_days = 3"),
                "quite_days",
            ),
        ];
        for (table, expected) in cases {
            let message = parse(table).unwrap_err().to_string();
            assert!(message.contains(expected), "{table:?} gave: {message}");
        }
    }

    #[test]
    fn favourites_still_being_played_are_left_out() {
        let chosen = in_order(&["a", "b", "c", "d"], &["b", "x"], &[], 10);
        assert_eq!(uris(&chosen), ["a", "c", "d"]);
    }

    #[test]
    fn the_listening_history_rules_out_more() {
        // "c" is not in the current top tracks, but it was played last week.
        let chosen = in_order(&["a", "b", "c", "d"], &["b"], &["c"], 10);
        assert_eq!(uris(&chosen), ["a", "d"]);
    }

    #[test]
    fn the_highest_ranked_are_taken_when_not_shuffling() {
        let chosen = in_order(&["a", "b", "c", "d", "e"], &[], &[], 2);
        assert_eq!(uris(&chosen), ["a", "b"]);
    }

    #[test]
    fn nothing_forgotten_gives_nothing() {
        assert!(in_order(&["a", "b"], &["a", "b"], &[], 10).is_empty());
        assert!(in_order(&[], &[], &[], 10).is_empty());
    }

    #[test]
    fn a_track_listed_twice_is_chosen_once() {
        let chosen = in_order(&["a", "a", "b"], &[], &[], 10);
        assert_eq!(uris(&chosen), ["a", "b"]);
    }

    #[test]
    fn shuffling_picks_differently_but_only_among_the_forgotten() {
        let all_time: Vec<String> = (1..=40).map(|n| format!("t{n}")).collect();
        let all_time: Vec<&str> = all_time.iter().map(String::as_str).collect();
        let pick = |seed: u64| {
            forgotten(
                tracks(&all_time),
                &tracks(&["t1", "t2"]),
                &set(&["t3"]),
                10,
                true,
                &mut Rng::with_seed(seed),
            )
        };
        let first = pick(1);
        let second = pick(2);

        for chosen in [&first, &second] {
            assert_eq!(chosen.len(), 10);
            let distinct: HashSet<&str> = uris(chosen).into_iter().collect();
            assert_eq!(distinct.len(), 10);
            assert!(!distinct.contains("t1") && !distinct.contains("t2"));
            assert!(!distinct.contains("t3"));
        }
        assert_ne!(uris(&first), uris(&second));
        assert_eq!(uris(&first), uris(&pick(1)));
    }
}
