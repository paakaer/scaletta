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

    /// Make the playlist longer or shorter from how far into it the user
    /// got in the last drives. Needs a login; without one it is skipped.
    #[serde(default = "default_adapt_length")]
    pub adapt_length: bool,

    /// After each update, write a line into the playlist's description
    /// saying what it holds and when it was updated. This replaces whatever
    /// description the playlist had.
    #[serde(default = "default_describe")]
    pub describe: bool,

    /// The shows to take episodes from, in playlist order.
    #[serde(default)]
    pub podcasts: Vec<PodcastConfig>,

    #[serde(default)]
    pub music: MusicConfig,

    /// The `[dailydrive.rotation]` table. When present, the podcasts the
    /// user follows take turns in the playlist, as often as the user
    /// actually listens to them.
    pub rotation: Option<RotationConfig>,
}

/// The `[dailydrive.rotation]` table: podcasts chosen from the ones the user
/// follows, learning from how much of each they hear.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RotationConfig {
    /// Podcast time per drive, in minutes. Shows listed under
    /// `[[dailydrive.podcasts]]` come on top of it.
    pub minutes: u32,

    /// Episodes longer than this go in only from shows in tier A.
    pub long_episode_minutes: u32,

    /// Followed shows to leave out of the rotation: IDs, links or URIs.
    pub exclude: Vec<String>,

    /// Subjects to look for new podcasts in, for example `economia`.
    pub topics: Vec<String>,

    /// How many podcasts the user does not follow to try, per week. `0`
    /// turns the search for new podcasts off.
    pub discover_per_week: u32,

    /// How many shows go in each tier, best listened to first: A, B, C...
    /// The shows past them all make up one more tier at the end. Without
    /// it, the tiers follow how many episodes the user gets through.
    pub tiers: Option<Vec<usize>>,

    /// How often each tier plays, in days, starting with A; one more than
    /// `tiers`, for the shows past them all. Given together with `tiers`.
    pub every_days: Option<Vec<i64>>,
}

impl Default for RotationConfig {
    fn default() -> Self {
        RotationConfig {
            minutes: 60,
            long_episode_minutes: 40,
            exclude: Vec::new(),
            topics: Vec::new(),
            discover_per_week: 2,
            tiers: None,
            every_days: None,
        }
    }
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

    /// This show's episodes take the first podcast slots of the pattern,
    /// ahead of the other shows. Meant for a news briefing.
    #[serde(default)]
    pub pinned: bool,

    /// Which episodes to take.
    #[serde(default)]
    pub mode: EpisodeMode,

    /// For `oldest_unplayed`: how many of the newest episodes to look
    /// through for unfinished ones.
    #[serde(default = "default_scan_limit")]
    pub scan_limit: u16,

    /// For `alternate_if_finished`: shows to fall back on, in order.
    #[serde(default)]
    pub alternates: Vec<AlternateConfig>,
}

/// How episodes are chosen from a show. Written in the settings as
/// `newest`, `oldest_unplayed` or `alternate_if_finished`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeMode {
    /// The newest episodes. Right for news.
    #[default]
    Newest,
    /// The oldest episodes not yet heard to the end. Right for a show you
    /// are working through in order.
    OldestUnplayed,
    /// The newest episode, unless you have finished it. In that case the
    /// newest unfinished episode of the first alternate show that has one.
    AlternateIfFinished,
}

impl EpisodeMode {
    /// Whether the mode depends on knowing which episodes were finished.
    pub fn needs_finished_episodes(self) -> bool {
        self != EpisodeMode::Newest
    }

    /// The name used in the settings file.
    pub fn as_str(self) -> &'static str {
        match self {
            EpisodeMode::Newest => "newest",
            EpisodeMode::OldestUnplayed => "oldest_unplayed",
            EpisodeMode::AlternateIfFinished => "alternate_if_finished",
        }
    }
}

/// One entry of a podcast's `alternates`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlternateConfig {
    /// The show: its ID, share link or URI.
    pub show: String,
    /// What to call the show in listings. Looked up on Spotify when left out.
    pub name: Option<String>,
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

    /// How the songs are divided among the three sources. Without it, every
    /// source that is switched on gets an equal share.
    pub shares: Option<SharesConfig>,
}

/// The `[dailydrive.music.shares]` table. The numbers are weights: `35`,
/// `35`, `30` and `7`, `7`, `6` mean the same. A source left out gets none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SharesConfig {
    pub top_tracks: u32,
    pub playlists: u32,
    pub genres: u32,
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

fn default_describe() -> bool {
    true
}

fn default_adapt_length() -> bool {
    true
}

fn default_scan_limit() -> u16 {
    50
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
            shares: None,
        }
    }
}

impl MusicConfig {
    /// The weight of each source, in the order top tracks, playlists,
    /// genres. A source that is switched off weighs nothing, whatever
    /// `shares` says.
    pub fn weights(&self) -> [u32; 3] {
        let switched_on = [
            self.top_tracks > 0,
            !self.playlists.is_empty(),
            !self.genres.is_empty(),
        ];
        let wanted = match self.shares {
            Some(shares) => [shares.top_tracks, shares.playlists, shares.genres],
            None => [1, 1, 1],
        };
        [0, 1, 2].map(|source| {
            if switched_on[source] {
                wanted[source]
            } else {
                0
            }
        })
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
            if !(1..=500).contains(&podcast.scan_limit) {
                return Err(Error::Config(format!(
                    "`scan_limit` for show {:?} must be between 1 and 500",
                    podcast.show
                )));
            }
            for alternate in &podcast.alternates {
                spotify_id(&alternate.show, "show")?;
            }
            let alternating = podcast.mode == EpisodeMode::AlternateIfFinished;
            if !alternating && !podcast.alternates.is_empty() {
                return Err(Error::Config(format!(
                    "show {:?} lists alternates, which are only used with \
                     mode = \"alternate_if_finished\"",
                    podcast.show
                )));
            }
            if alternating && podcast.episodes != 1 {
                return Err(Error::Config(format!(
                    "show {:?} uses mode = \"alternate_if_finished\", which takes \
                     one episode; remove `episodes` or set it to 1",
                    podcast.show
                )));
            }
        }
        if self.music.shares.is_some() && self.music.weights() == [0, 0, 0] {
            return Err(Error::Config(
                "[dailydrive.music.shares] gives no weight to any source that is \
                 switched on"
                    .to_string(),
            ));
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
        if let Some(rotation) = &self.rotation {
            for show in &rotation.exclude {
                spotify_id(show, "show")?;
            }
            if rotation.minutes == 0 {
                return Err(Error::Config(
                    "[dailydrive.rotation] `minutes` must be more than 0; to stop the \
                     rotation, remove the table"
                        .to_string(),
                ));
            }
            if rotation.discover_per_week > 7 {
                return Err(Error::Config(
                    "[dailydrive.rotation] `discover_per_week` can be at most 7".to_string(),
                ));
            }
            match (&rotation.tiers, &rotation.every_days) {
                (None, None) => {}
                (Some(tiers), Some(every_days)) => {
                    if tiers.is_empty() || tiers.len() > 24 || tiers.contains(&0) {
                        return Err(Error::Config(
                            "[dailydrive.rotation] `tiers` needs from 1 to 24 sizes, each at \
                             least 1"
                                .to_string(),
                        ));
                    }
                    if every_days.len() != tiers.len() + 1 || every_days.iter().any(|d| *d < 1) {
                        return Err(Error::Config(format!(
                            "[dailydrive.rotation] `every_days` needs {} numbers of days, at \
                             least 1 each: one per tier in `tiers` and one for the shows past \
                             them",
                            tiers.len() + 1
                        )));
                    }
                }
                _ => {
                    return Err(Error::Config(
                        "[dailydrive.rotation] `tiers` and `every_days` go together: give \
                         both, or neither to let the tiers follow your listening"
                            .to_string(),
                    ));
                }
            }
            if let Some(blank) = rotation.topics.iter().find(|topic| topic.trim().is_empty()) {
                return Err(Error::Config(format!("{blank:?} is not a topic")));
            }
        }
        if self.podcasts.is_empty() && self.rotation.is_none() && self.songs == 0 {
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
        assert!(settings.describe);
        assert!(settings.podcasts.is_empty());
        assert_eq!(settings.rotation, None);
        assert_eq!(settings.music, MusicConfig::default());
        assert_eq!(settings.music.top_tracks, 30);
        // Only top tracks are switched on, so they carry all the weight.
        assert_eq!(settings.music.weights(), [1, 0, 0]);
    }

    #[test]
    fn an_empty_rotation_table_takes_the_defaults() {
        let settings = parse(&format!("playlist = \"{PLAYLIST}\"\n[rotation]\n")).unwrap();
        assert_eq!(settings.rotation, Some(RotationConfig::default()));
        assert_eq!(RotationConfig::default().minutes, 60);
    }

    #[test]
    fn reads_the_rotation() {
        let settings = parse(&format!(
            r#"
            playlist = "{PLAYLIST}"
            songs = 0

            [rotation]
            minutes = 45
            long_episode_minutes = 30
            exclude = ["{SHOW}"]
            topics = ["economia"]
            discover_per_week = 0
            tiers = [3, 4]
            every_days = [1, 3, 7]
            "#
        ))
        .unwrap();
        let rotation = settings.rotation.unwrap();
        assert_eq!(rotation.minutes, 45);
        assert_eq!(rotation.long_episode_minutes, 30);
        assert_eq!(rotation.exclude, [SHOW]);
        assert_eq!(rotation.topics, ["economia"]);
        assert_eq!(rotation.discover_per_week, 0);
        assert_eq!(rotation.tiers, Some(vec![3, 4]));
        assert_eq!(rotation.every_days, Some(vec![1, 3, 7]));
    }

    #[test]
    fn rejects_a_rotation_that_cannot_work() {
        let base = format!("playlist = \"{PLAYLIST}\"\n[rotation]\n");
        for (extra, expected) in [
            ("minutes = 0", "minutes"),
            ("discover_per_week = 8", "at most 7"),
            ("topics = [\" \"]", "not a topic"),
            ("exclude = [\"not a show\"]", "show"),
            ("speed = 2", "unknown field"),
            ("tiers = []\nevery_days = [1]", "from 1 to 24 sizes"),
            (
                "tiers = [5, 0]\nevery_days = [1, 2, 3]",
                "from 1 to 24 sizes",
            ),
            (
                "tiers = [5, 7]\nevery_days = [1, 2]",
                "needs 3 numbers of days",
            ),
            ("tiers = [5]\nevery_days = [1, 0]", "at least 1"),
            ("tiers = [5, 7]", "go together"),
        ] {
            let error = parse(&format!("{base}{extra}")).unwrap_err().to_string();
            assert!(error.contains(expected), "{extra}: {error}");
        }
    }

    #[test]
    fn reads_episode_modes_and_alternates() {
        let settings = parse(&format!(
            r#"
            playlist = "{PLAYLIST}"
            describe = false

            [[podcasts]]
            show = "{SHOW}"

            [[podcasts]]
            show = "{SHOW}"
            mode = "oldest_unplayed"
            scan_limit = 120
            episodes = 2

            [[podcasts]]
            show = "{SHOW}"
            mode = "alternate_if_finished"
            alternates = [
                {{ show = "6z4NLXyHPga1UmSJsPK7G1", name = "Backup" }},
                {{ show = "spotify:show:3IM0lmZxpFAY7CwMuv9H4g" }},
            ]
            "#
        ))
        .unwrap();

        assert!(!settings.describe);
        assert_eq!(settings.podcasts[0].mode, EpisodeMode::Newest);
        assert_eq!(settings.podcasts[0].scan_limit, 50);
        assert_eq!(settings.podcasts[1].mode, EpisodeMode::OldestUnplayed);
        assert_eq!(settings.podcasts[1].scan_limit, 120);
        assert_eq!(settings.podcasts[2].mode, EpisodeMode::AlternateIfFinished);
        assert_eq!(settings.podcasts[2].alternates.len(), 2);
        assert_eq!(
            settings.podcasts[2].alternates[0].name.as_deref(),
            Some("Backup")
        );
        assert_eq!(settings.podcasts[2].alternates[1].name, None);
    }

    #[test]
    fn shares_weigh_only_the_sources_that_are_switched_on() {
        let music = |table: &str| {
            parse(&format!("playlist = \"{PLAYLIST}\"\n{table}"))
                .unwrap()
                .music
        };

        // No shares given: equal weight for what is switched on.
        let all_three = format!("[music]\nplaylists = [\"{PLAYLIST}\"]\ngenres = [\"jazz\"]");
        assert_eq!(music(&all_three).weights(), [1, 1, 1]);
        assert_eq!(music("[music]\ngenres = [\"jazz\"]").weights(), [1, 0, 1]);
        assert_eq!(
            music("[music]\ntop_tracks = 0\ngenres = [\"jazz\"]").weights(),
            [0, 0, 1]
        );

        // Shares given: used as written, except for sources that are off.
        let shared = format!(
            "[music]\nplaylists = [\"{PLAYLIST}\"]\ngenres = [\"jazz\"]\n\
             [music.shares]\ntop_tracks = 35\nplaylists = 35\ngenres = 30"
        );
        assert_eq!(music(&shared).weights(), [35, 35, 30]);
        let no_playlists = "[music]\ngenres = [\"jazz\"]\n[music.shares]\ntop_tracks = 2\nplaylists = 5\ngenres = 1";
        assert_eq!(music(no_playlists).weights(), [2, 0, 1]);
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
            (
                &format!(
                    "playlist = \"{PLAYLIST}\"\n[[podcasts]]\nshow = \"{SHOW}\"\nmode = \"random\""
                ),
                "unknown variant",
            ),
            (
                &format!(
                    "playlist = \"{PLAYLIST}\"\n[[podcasts]]\nshow = \"{SHOW}\"\nscan_limit = 0"
                ),
                "between 1 and 500",
            ),
            (
                &format!(
                    "playlist = \"{PLAYLIST}\"\n[[podcasts]]\nshow = \"{SHOW}\"\n\
                     alternates = [{{ show = \"{SHOW}\" }}]"
                ),
                "only used with",
            ),
            (
                &format!(
                    "playlist = \"{PLAYLIST}\"\n[[podcasts]]\nshow = \"{SHOW}\"\n\
                     mode = \"alternate_if_finished\"\nepisodes = 2"
                ),
                "takes one episode",
            ),
            (
                &format!(
                    "playlist = \"{PLAYLIST}\"\n[[podcasts]]\nshow = \"{SHOW}\"\n\
                     mode = \"alternate_if_finished\"\nalternates = [{{ show = \"nope/x\" }}]"
                ),
                "show ID",
            ),
            (
                &format!("playlist = \"{PLAYLIST}\"\n[music.shares]\ngenres = 5"),
                "no weight",
            ),
            (
                &format!("playlist = \"{PLAYLIST}\"\n[music.shares]\ntop = 5"),
                "unknown field",
            ),
        ];
        for (table, expected) in cases {
            let message = parse(table).unwrap_err().to_string();
            assert!(message.contains(expected), "{table:?} gave: {message}");
        }
    }
}
