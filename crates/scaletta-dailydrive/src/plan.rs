use std::collections::HashSet;

use fastrand::Rng;
use scaletta_core::{Episode, Item, SEARCH_LIMIT_MAX, Show, Track, spotify_id};

use crate::config::DailyDriveConfig;
use crate::error::{Error, Result};
use crate::mix::mix;
use crate::select::select_music;
use crate::source::Source;
use crate::state::State;

/// What a run decided to put in the playlist.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The playlist contents, in playing order.
    pub items: Vec<Item>,
    /// Things worth telling the user that did not stop the run.
    pub notes: Vec<String>,
}

impl Plan {
    /// The items as Spotify URIs, which is what updating a playlist takes.
    pub fn uris(&self) -> Vec<String> {
        self.items
            .iter()
            .map(|item| item.uri().to_string())
            .collect()
    }

    pub fn episode_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| matches!(item, Item::Episode(_)))
            .count()
    }

    pub fn track_count(&self) -> usize {
        self.items.len() - self.episode_count()
    }

    /// The URIs of the episodes, in playlist order.
    pub fn episode_uris(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|item| matches!(item, Item::Episode(_)))
            .map(|item| item.uri().to_string())
            .collect()
    }

    /// The songs, in playlist order.
    pub fn tracks(&self) -> Vec<Track> {
        self.items
            .iter()
            .filter_map(|item| match item {
                Item::Track(track) => Some(track.clone()),
                Item::Episode(_) => None,
            })
            .collect()
    }
}

/// What a podcast refresh found.
#[derive(Debug, Clone, PartialEq)]
pub enum Refresh {
    /// The shows have nothing newer than what the playlist already holds.
    Unchanged { notes: Vec<String> },
    /// There are newer episodes; this is the playlist with them swapped in.
    Changed(Plan),
}

/// Looks for newer episodes and, if there are any, plans the playlist again
/// with the songs of the last full run.
///
/// Rewriting a playlist can disturb someone who is listening to it, so
/// nothing is planned when the episodes are the ones already there. The
/// same goes for a moment when no episodes are found at all: a playlist
/// that has podcasts is not replaced by one without.
pub fn refresh_podcasts(
    source: &mut impl Source,
    settings: &DailyDriveConfig,
    market: Option<&str>,
    previous: &State,
) -> Result<Refresh> {
    let mut notes = Vec::new();
    let (pinned, episodes) = gather_episodes(source, settings, market, &mut notes)?;

    // Pinned episodes first, then the rest: the order `mix` puts them in.
    let found: Vec<&str> = pinned
        .iter()
        .chain(&episodes)
        .map(|episode| episode.uri.as_str())
        .collect();
    if found.is_empty() || found == previous.episode_uris {
        return Ok(Refresh::Unchanged { notes });
    }

    let items = mix(pinned, episodes, previous.tracks.clone(), &settings.pattern);
    Ok(Refresh::Changed(Plan { items, notes }))
}

/// Gathers episodes and songs and decides the playlist. Nothing is changed
/// on Spotify; the caller writes the plan if it wants to.
///
/// Any failed lookup ends the run with an error. A playlist built from half
/// the sources would replace a good one, so stopping is the safer outcome.
pub fn plan(
    source: &mut impl Source,
    settings: &DailyDriveConfig,
    market: Option<&str>,
    rng: &mut Rng,
) -> Result<Plan> {
    let mut notes = Vec::new();
    let (pinned, episodes) = gather_episodes(source, settings, market, &mut notes)?;
    let tracks = gather_music(source, settings, market, rng, &mut notes)?;

    let items = mix(pinned, episodes, tracks, &settings.pattern);
    if items.is_empty() {
        return Err(Error::Empty);
    }
    Ok(Plan { items, notes })
}

/// Fetches the newest episodes of every configured show. Returns the pinned
/// ones and the rest separately, each in the order the shows are listed.
fn gather_episodes(
    source: &mut impl Source,
    settings: &DailyDriveConfig,
    market: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<(Vec<Episode>, Vec<Episode>)> {
    let mut pinned = Vec::new();
    let mut episodes = Vec::new();
    let mut seen = HashSet::new();

    for podcast in &settings.podcasts {
        // A name given in the settings saves a request to look it up.
        let show = match &podcast.name {
            Some(name) => Show {
                id: spotify_id(&podcast.show, "show")?,
                name: name.clone(),
            },
            None => source.show(&podcast.show, market)?,
        };

        let found = source.show_episodes(&show, podcast.episodes, market)?;
        if found.is_empty() {
            notes.push(format!("No episodes found for {}.", show.name));
        }

        let destination = if podcast.pinned {
            &mut pinned
        } else {
            &mut episodes
        };
        // The same show may be listed twice; keep each episode once.
        destination.extend(
            found
                .into_iter()
                .filter(|episode| seen.insert(episode.uri.clone())),
        );
    }
    Ok((pinned, episodes))
}

/// Fetches songs from every configured source and chooses among them.
fn gather_music(
    source: &mut impl Source,
    settings: &DailyDriveConfig,
    market: Option<&str>,
    rng: &mut Rng,
    notes: &mut Vec<String>,
) -> Result<Vec<Track>> {
    if settings.songs == 0 {
        return Ok(Vec::new());
    }
    let music = &settings.music;

    let mut familiar = Vec::new();
    for playlist in &music.playlists {
        familiar.extend(source.playlist_tracks(playlist)?);
    }
    if music.top_tracks > 0 {
        familiar.extend(source.top_tracks(music.top_tracks_range, music.top_tracks)?);
    }

    let mut discovery = Vec::new();
    for genre in &music.genres {
        // Quotes keep a genre of several words together: `genre:"indie pop"`.
        let query = format!("genre:\"{}\"", genre.trim().replace('"', ""));
        discovery.extend(source.search_tracks(&query, SEARCH_LIMIT_MAX, market)?);
    }

    let tracks = select_music(familiar, discovery, settings.songs, settings.shuffle, rng);
    if tracks.len() < settings.songs {
        notes.push(format!(
            "Found only {} of the {} songs asked for.",
            tracks.len(),
            settings.songs
        ));
    }
    Ok(tracks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tests::{PLAYLIST, SHOW, parse};
    use scaletta_core::TimeRange;

    const OTHER_SHOW: &str = "6z4NLXyHPga1UmSJsPK7G1";

    /// Stands in for Spotify: answers from simple rules and writes down
    /// every call, so a test can check what was asked.
    #[derive(Default)]
    struct FakeSpotify {
        calls: Vec<String>,
        /// How many top tracks the user has. Fewer may be returned than asked.
        top_tracks_available: usize,
        /// Shows that have no episodes at the moment.
        silent_shows: Vec<&'static str>,
        /// Shows Spotify does not know.
        unknown_shows: Vec<&'static str>,
    }

    fn numbered(prefix: &str, count: usize) -> Vec<Track> {
        (1..=count)
            .map(|n| Track {
                uri: format!("{prefix}{n}"),
                name: format!("Song {prefix}{n}"),
                artists: vec![],
            })
            .collect()
    }

    impl Source for FakeSpotify {
        fn show(&mut self, show: &str, market: Option<&str>) -> scaletta_core::Result<Show> {
            self.calls.push(format!("show {show} {market:?}"));
            if self.unknown_shows.contains(&show) {
                return Err(scaletta_core::Error::Api {
                    status: 404,
                    message: "Resource not found".to_string(),
                });
            }
            Ok(Show {
                id: show.to_string(),
                name: format!("Looked-up {show}"),
            })
        }

        fn show_episodes(
            &mut self,
            show: &Show,
            limit: u8,
            market: Option<&str>,
        ) -> scaletta_core::Result<Vec<Episode>> {
            self.calls
                .push(format!("episodes {} {limit} {market:?}", show.id));
            if self.silent_shows.contains(&show.id.as_str()) {
                return Ok(Vec::new());
            }
            Ok((1..=limit)
                .map(|n| Episode {
                    uri: format!("{}/e{n}", show.name),
                    name: format!("Episode {n}"),
                    show: show.name.clone(),
                })
                .collect())
        }

        fn top_tracks(
            &mut self,
            range: TimeRange,
            count: usize,
        ) -> scaletta_core::Result<Vec<Track>> {
            self.calls.push(format!("top {range} {count}"));
            Ok(numbered("top", count.min(self.top_tracks_available)))
        }

        fn search_tracks(
            &mut self,
            query: &str,
            limit: u8,
            market: Option<&str>,
        ) -> scaletta_core::Result<Vec<Track>> {
            self.calls
                .push(format!("search {query} {limit} {market:?}"));
            Ok(numbered(&format!("{query}#"), limit.into()))
        }

        fn playlist_tracks(&mut self, playlist: &str) -> scaletta_core::Result<Vec<Track>> {
            self.calls.push(format!("playlist {playlist}"));
            Ok(numbered("list", 3))
        }
    }

    fn uris(plan: &Plan) -> Vec<String> {
        plan.uris()
    }

    /// Runs `plan` with songs taken in order, so the result is predictable.
    fn run(spotify: &mut FakeSpotify, table: &str) -> Result<Plan> {
        let settings = parse(&format!(
            "playlist = \"{PLAYLIST}\"\nshuffle = false\n{table}"
        ))?;
        plan(spotify, &settings, Some("IT"), &mut Rng::with_seed(1))
    }

    #[test]
    fn builds_the_playlist_from_shows_and_top_tracks() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 50,
            ..FakeSpotify::default()
        };
        let result = run(
            &mut spotify,
            &format!(
                r#"
                pattern = "PMM"
                songs = 4
                [[podcasts]]
                show = "{SHOW}"
                name = "News"
                pinned = true
                [[podcasts]]
                show = "{OTHER_SHOW}"
                episodes = 2
                "#
            ),
        )
        .unwrap();

        let looked_up = format!("Looked-up {OTHER_SHOW}");
        assert_eq!(
            uris(&result),
            [
                "News/e1".to_string(),
                format!("{looked_up}/e1"),
                "top1".to_string(),
                "top2".to_string(),
                format!("{looked_up}/e2"),
                "top3".to_string(),
                "top4".to_string(),
            ]
        );
        assert_eq!(result.episode_count(), 3);
        assert_eq!(result.track_count(), 4);
        assert!(result.notes.is_empty(), "{:?}", result.notes);

        // The named show is not looked up; the market is passed along.
        assert_eq!(
            spotify.calls,
            [
                format!("episodes {SHOW} 1 Some(\"IT\")"),
                format!("show {OTHER_SHOW} Some(\"IT\")"),
                format!("episodes {OTHER_SHOW} 2 Some(\"IT\")"),
                "top short 30".to_string(),
            ]
        );
    }

    #[test]
    fn genres_are_searched_in_quotes_and_supply_half_the_songs() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 50,
            ..FakeSpotify::default()
        };
        let result = run(
            &mut spotify,
            "songs = 4\n[music]\ngenres = [\"indie pop\", \" jazz \"]",
        )
        .unwrap();

        assert_eq!(
            uris(&result),
            [
                "top1",
                "top2",
                "genre:\"indie pop\"#1",
                "genre:\"indie pop\"#2"
            ]
        );
        assert!(
            spotify
                .calls
                .contains(&"search genre:\"indie pop\" 10 Some(\"IT\")".to_string())
        );
        assert!(
            spotify
                .calls
                .contains(&"search genre:\"jazz\" 10 Some(\"IT\")".to_string())
        );
    }

    #[test]
    fn source_playlists_come_before_top_tracks() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 50,
            ..FakeSpotify::default()
        };
        let result = run(
            &mut spotify,
            &format!("songs = 5\n[music]\nplaylists = [\"{PLAYLIST}\"]\ntop_tracks = 10\ntop_tracks_range = \"long\""),
        )
        .unwrap();

        assert_eq!(uris(&result), ["list1", "list2", "list3", "top1", "top2"]);
        assert_eq!(
            spotify.calls,
            [format!("playlist {PLAYLIST}"), "top long 10".to_string()]
        );
    }

    #[test]
    fn switched_off_sources_are_not_asked() {
        let mut spotify = FakeSpotify::default();
        let table = format!("songs = 0\n[[podcasts]]\nshow = \"{SHOW}\"\nname = \"News\"");
        let result = run(&mut spotify, &table).unwrap();

        assert_eq!(uris(&result), ["News/e1"]);
        assert_eq!(spotify.calls, [format!("episodes {SHOW} 1 Some(\"IT\")")]);

        // `top_tracks = 0` turns that source off on its own.
        let mut spotify = FakeSpotify::default();
        let table = format!("[music]\ntop_tracks = 0\nplaylists = [\"{PLAYLIST}\"]");
        run(&mut spotify, &table).unwrap();
        assert_eq!(spotify.calls, [format!("playlist {PLAYLIST}")]);
    }

    #[test]
    fn a_failed_lookup_stops_the_run() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 50,
            unknown_shows: vec![OTHER_SHOW],
            ..FakeSpotify::default()
        };
        let table = format!(
            "[[podcasts]]\nshow = \"{SHOW}\"\nname = \"News\"\n[[podcasts]]\nshow = \"{OTHER_SHOW}\""
        );

        let error = run(&mut spotify, &table).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Spotify answered 404: Resource not found"
        );
        // It stopped there: no music was fetched for a playlist that will not be written.
        assert!(!spotify.calls.iter().any(|call| call.starts_with("top")));
    }

    #[test]
    fn a_show_without_episodes_is_mentioned_but_does_not_stop_the_run() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 50,
            silent_shows: vec![SHOW],
            ..FakeSpotify::default()
        };
        let table = format!("songs = 2\n[[podcasts]]\nshow = \"{SHOW}\"\nname = \"News\"");
        let result = run(&mut spotify, &table).unwrap();

        assert_eq!(uris(&result), ["top1", "top2"]);
        assert_eq!(result.notes, ["No episodes found for News."]);
    }

    #[test]
    fn says_so_when_there_are_fewer_songs_than_asked_for() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 3,
            ..FakeSpotify::default()
        };
        let result = run(&mut spotify, "songs = 19").unwrap();

        assert_eq!(result.track_count(), 3);
        assert_eq!(result.notes, ["Found only 3 of the 19 songs asked for."]);
    }

    #[test]
    fn finding_nothing_at_all_is_an_error() {
        let mut spotify = FakeSpotify {
            silent_shows: vec![SHOW],
            ..FakeSpotify::default()
        };
        let table = format!("[[podcasts]]\nshow = \"{SHOW}\"\nname = \"News\"");

        let error = run(&mut spotify, &table).unwrap_err();
        assert!(matches!(error, Error::Empty), "{error}");
    }

    /// The state a full run would have left: `episodes` in the playlist and
    /// two saved songs.
    fn state_with(episodes: &[&str]) -> State {
        State {
            episode_uris: episodes.iter().map(|uri| uri.to_string()).collect(),
            tracks: vec![crate::state::tests::track(1), crate::state::tests::track(2)],
            updated_at: 100,
            music_chosen_at: 100,
        }
    }

    fn refresh(spotify: &mut FakeSpotify, table: &str, previous: &State) -> Result<Refresh> {
        let settings = parse(&format!("playlist = \"{PLAYLIST}\"\n{table}"))?;
        refresh_podcasts(spotify, &settings, Some("IT"), previous)
    }

    fn two_shows() -> String {
        format!(
            "pattern = \"PM\"\n[[podcasts]]\nshow = \"{OTHER_SHOW}\"\nname = \"Talk\"\n\
             [[podcasts]]\nshow = \"{SHOW}\"\nname = \"News\"\npinned = true"
        )
    }

    #[test]
    fn refresh_does_nothing_when_the_episodes_are_already_there() {
        let mut spotify = FakeSpotify::default();
        // Pinned first, then the rest, which is the order in the playlist.
        let previous = state_with(&["News/e1", "Talk/e1"]);

        let outcome = refresh(&mut spotify, &two_shows(), &previous).unwrap();
        assert_eq!(outcome, Refresh::Unchanged { notes: vec![] });
    }

    #[test]
    fn refresh_swaps_in_new_episodes_and_keeps_the_saved_songs() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 50,
            ..FakeSpotify::default()
        };
        let previous = state_with(&["News/an-older-episode", "Talk/e1"]);

        let outcome = refresh(&mut spotify, &two_shows(), &previous).unwrap();
        let Refresh::Changed(result) = outcome else {
            panic!("expected a new plan, got {outcome:?}");
        };

        assert_eq!(uris(&result), ["News/e1", "Talk/e1", "saved1", "saved2"]);
        // Only the shows were asked; no music was fetched.
        assert_eq!(
            spotify.calls,
            [
                format!("episodes {OTHER_SHOW} 1 Some(\"IT\")"),
                format!("episodes {SHOW} 1 Some(\"IT\")"),
            ]
        );
        // What gets remembered next: the new episodes, the same songs.
        let next = State::after_refresh(&result, &previous, 900);
        assert_eq!(next.episode_uris, ["News/e1", "Talk/e1"]);
        assert_eq!(next.tracks, previous.tracks);
        assert_eq!(next.music_chosen_at, 100);
    }

    #[test]
    fn refresh_leaves_the_playlist_alone_when_no_episodes_are_found() {
        let mut spotify = FakeSpotify {
            silent_shows: vec![SHOW, OTHER_SHOW],
            ..FakeSpotify::default()
        };
        let previous = state_with(&["News/e1", "Talk/e1"]);

        let outcome = refresh(&mut spotify, &two_shows(), &previous).unwrap();
        assert_eq!(
            outcome,
            Refresh::Unchanged {
                notes: vec![
                    "No episodes found for Talk.".to_string(),
                    "No episodes found for News.".to_string(),
                ]
            }
        );
    }

    #[test]
    fn refresh_stops_on_a_failed_lookup() {
        let mut spotify = FakeSpotify {
            unknown_shows: vec![SHOW],
            ..FakeSpotify::default()
        };
        let table = format!("[[podcasts]]\nshow = \"{SHOW}\"");

        let error = refresh(&mut spotify, &table, &state_with(&["x"])).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Spotify answered 404: Resource not found"
        );
    }

    #[test]
    fn a_show_listed_twice_contributes_each_episode_once() {
        let mut spotify = FakeSpotify::default();
        let table = format!(
            "songs = 0\n[[podcasts]]\nshow = \"{SHOW}\"\nname = \"News\"\npinned = true\n\
             [[podcasts]]\nshow = \"{SHOW}\"\nname = \"News\"\nepisodes = 2"
        );
        let result = run(&mut spotify, &table).unwrap();

        assert_eq!(uris(&result), ["News/e1", "News/e2"]);
    }
}
