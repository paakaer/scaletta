use std::collections::{HashMap, HashSet};

use fastrand::Rng;
use scaletta_core::{
    EPISODES_LIMIT_MAX, Episode, Item, SCOPE_RECENTLY_PLAYED, SEARCH_LIMIT_MAX, Show, TimeRange,
    Track, format_utc, spotify_id,
};

use crate::config::{DailyDriveConfig, EpisodeMode, PodcastConfig};
use crate::error::{Error, Result};
use crate::mix::mix;
use crate::rotation::{Heard, RotationState, heard, rotate};
use crate::select::{Pools, select_music};
use crate::source::{Source, newest_episodes};
use crate::state::State;
use crate::usage::{DriveUse, adjust, capacity, measure, remember, scaled};

/// How many past drives' songs are held back, so that the songs change
/// from day to day.
const SONG_MEMORY: usize = 3;
/// How many top tracks to choose from, for each song wanted. Choosing 25
/// songs out of 30 gave nearly the same playlist every day.
const POOL_PER_SONG: usize = 3;

/// What a run decided to put in the playlist.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The playlist contents, in playing order.
    pub items: Vec<Item>,
    /// Things worth telling the user that did not stop the run.
    pub notes: Vec<String>,
    /// What the podcast rotation decided and learned, when it is switched on.
    pub rotation: Option<RotationState>,
    /// How each show in the rotation stands, and why it is in or out.
    pub rotation_report: Vec<String>,
    /// How far the user got in the last drives, newest last.
    pub uses: Vec<DriveUse>,
    /// How much longer or shorter than the settings this playlist is made.
    pub length_factor: f64,
    /// What was learned from the last drive, and the length that follows.
    pub length_report: Vec<String>,
    /// The songs of the last few full runs, this one included, by URI,
    /// newest last. The next run holds them back.
    pub recent_songs: Vec<Vec<String>>,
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

    /// A line for the playlist's description: what it holds and when it was
    /// last updated. `now_secs` is the time of the update, in seconds since
    /// 1970.
    pub fn description(&self, podcasts_only: bool, now_secs: u64) -> String {
        let what_happened = if podcasts_only {
            "Podcasts refreshed"
        } else {
            "Rebuilt"
        };
        format!(
            "{} songs and {} episodes. {what_happened} by scaletta on {}.",
            self.track_count(),
            self.episode_count(),
            format_utc(now_secs)
        )
    }
}

/// What a podcast refresh found.
///
/// Clippy suggests boxing the large `Plan` so the enum takes less room, which
/// matters for values stored by the thousand. One of these is made per run.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Refresh {
    /// The shows have nothing newer than what the playlist already holds.
    Unchanged { notes: Vec<String> },
    /// There are newer episodes; this is the playlist with them swapped in.
    Changed(Plan),
}

/// Gathers episodes and songs and decides the playlist. Nothing is changed
/// on Spotify; the caller writes the plan if it wants to.
///
/// Any failed lookup ends the run with an error. A playlist built from half
/// the sources would replace a good one, so stopping is the safer outcome.
///
/// `previous` is what the last run left behind, which the podcast rotation
/// learns from. `now` is the time of the run, in seconds since 1970.
pub fn plan(
    source: &mut impl Source,
    settings: &DailyDriveConfig,
    market: Option<&str>,
    rng: &mut Rng,
    previous: Option<&State>,
    now: u64,
) -> Result<Plan> {
    let mut notes = Vec::new();

    // How far the user got last time decides how long this one is.
    let mut uses = previous.map(|state| state.uses.clone()).unwrap_or_default();
    let mut length_factor = previous.map_or(1.0, |state| state.length_factor);
    let mut length_report = Vec::new();
    let measurable = previous.is_some_and(|state| !state.item_uris.is_empty())
        && settings.adapt_length
        && source.knows_finished_episodes();
    // Songs played are read from recently played. Without that permission
    // the length stays as it was, which is better than no drive at all.
    let can_measure = source.has_permission(SCOPE_RECENTLY_PLAYED);
    if measurable && !can_measure {
        notes.push(missing_permission(
            SCOPE_RECENTLY_PLAYED,
            "the drive keeps its length instead of following how far you got",
        ));
    }
    if let Some(previous) = previous
        && measurable
        && can_measure
    {
        let playlist_uri = format!(
            "spotify:playlist:{}",
            spotify_id(&settings.playlist, "playlist")?
        );
        let used = measure(
            source,
            &previous.item_uris,
            previous.music_chosen_at,
            previous.length_factor,
            &playlist_uri,
            market,
        )?;
        length_report.push(if used.reached == 0 {
            "Nothing from the last drive was played, so its length is kept.".to_string()
        } else {
            format!(
                "Last drive: you got to item {} of {}, with {} episode(s) heard.",
                used.reached, used.items, used.episodes_heard
            )
        });
        uses = remember(uses, used);
        length_factor = adjust(length_factor, &uses);
    }
    let mut effective = settings.clone();
    if settings.adapt_length {
        effective.songs = scaled(settings.songs, length_factor, 1);
        if let Some(rotation) = &mut effective.rotation {
            let minutes = usize::try_from(rotation.minutes).unwrap_or(usize::MAX);
            rotation.minutes = u32::try_from(scaled(minutes, length_factor, 5)).unwrap_or(u32::MAX);
        }
        if (length_factor - 1.0).abs() > 1e-9 {
            let podcast_minutes = effective
                .rotation
                .as_ref()
                .map(|rotation| format!(" and {} minutes of podcasts", rotation.minutes))
                .unwrap_or_default();
            length_report.push(format!(
                "From how far you get, this drive has {} songs{podcast_minutes} ({:.0}% of \
                 your settings).",
                effective.songs,
                length_factor * 100.0
            ));
        }
    }
    let settings = &effective;

    let (pinned, mut episodes) = gather_episodes(source, settings, market, &[], &mut notes)?;

    let mut rotation = None;
    let mut rotation_report = Vec::new();
    if let Some(rotation_settings) = &settings.rotation {
        let today = i64::try_from(now / 86_400).unwrap_or(i64::MAX);
        let outcome = rotate(
            source,
            rotation_settings,
            &listed_shows(settings)?,
            previous.and_then(|state| state.rotation.as_ref()),
            today,
            capacity(&uses),
            market,
        )?;
        add_new(&mut episodes, &pinned, &outcome.state.episodes);
        rotation = Some(outcome.state);
        rotation_report = outcome.report;
    }

    let earlier_songs = previous.map(State::recent_songs).unwrap_or_default();
    let tracks = gather_music(source, settings, market, &earlier_songs, rng, &mut notes)?;
    let mut recent_songs = earlier_songs;
    recent_songs.push(tracks.iter().map(|track| track.uri.clone()).collect());
    let extra = recent_songs.len().saturating_sub(SONG_MEMORY);
    recent_songs.drain(..extra);

    let items = mix(pinned, episodes, tracks, &settings.pattern);
    if items.is_empty() {
        return Err(Error::Empty);
    }
    explain_layout(&items, &mut notes);
    Ok(Plan {
        items,
        notes,
        rotation,
        rotation_report,
        uses,
        length_factor,
        length_report,
        recent_songs,
    })
}

/// The note for a part of the drive left out because the login lacks the
/// permission `scope`. `consequence` says what happens instead.
pub(crate) fn missing_permission(scope: &str, consequence: &str) -> String {
    format!(
        "Your Spotify login does not include the permission `{scope}`, so {consequence}. \
         Run `scaletta auth login` once to grant it."
    )
}

/// Says why a playlist may not look like its pattern: once the songs run
/// out, the remaining episodes follow one another.
fn explain_layout(items: &[Item], notes: &mut Vec<String>) {
    let has_songs = items.iter().any(|item| matches!(item, Item::Track(_)));
    let trailing = items
        .iter()
        .rev()
        .take_while(|item| matches!(item, Item::Episode(_)))
        .count();
    if has_songs && trailing > 1 {
        notes.push(format!(
            "The songs ran out before the episodes, so the last {trailing} episodes play one \
             after another. Ask for more songs, list fewer shows, or let the podcasts you \
             follow take turns with [dailydrive.rotation]."
        ));
    }
}

/// The IDs of the shows the settings list one by one, alternates included.
fn listed_shows(settings: &DailyDriveConfig) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for podcast in &settings.podcasts {
        ids.push(spotify_id(&podcast.show, "show")?);
        for alternate in &podcast.alternates {
            ids.push(spotify_id(&alternate.show, "show")?);
        }
    }
    Ok(ids)
}

/// Appends the rotation's episodes, leaving out any already there.
fn add_new(episodes: &mut Vec<Episode>, pinned: &[Episode], extra: &[Episode]) {
    for episode in extra {
        let present = pinned
            .iter()
            .chain(episodes.iter())
            .any(|e| e.uri == episode.uri);
        if !present {
            episodes.push(episode.clone());
        }
    }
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
    // A newest episode already in the playlist stays, even once heard:
    // taking it out would rewrite the playlist under someone listening.
    let (pinned, mut episodes) =
        gather_episodes(source, settings, market, &previous.episode_uris, &mut notes)?;
    // The rotation's picks stay as the last full run chose them, so the
    // drive does not change its mind halfway through the day.
    if let Some(rotation) = &previous.rotation {
        add_new(&mut episodes, &pinned, &rotation.episodes);
    }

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
    Ok(Refresh::Changed(Plan {
        items,
        notes,
        rotation: previous.rotation.clone(),
        rotation_report: Vec::new(),
        uses: previous.uses.clone(),
        length_factor: previous.length_factor,
        length_report: Vec::new(),
        recent_songs: previous.recent_songs(),
    }))
}

/// Fetches the episodes of every configured show, each according to its
/// mode. Returns the pinned ones and the rest separately, each in the order
/// the shows are listed.
fn gather_episodes(
    source: &mut impl Source,
    settings: &DailyDriveConfig,
    market: Option<&str>,
    keep: &[String],
    notes: &mut Vec<String>,
) -> Result<(Vec<Episode>, Vec<Episode>)> {
    let mut pinned = Vec::new();
    let mut episodes = Vec::new();
    let mut seen = HashSet::new();

    for podcast in &settings.podcasts {
        // Without this, Spotify reports every episode as unfinished and the
        // mode would quietly pick the wrong ones.
        if podcast.mode.needs_finished_episodes() && !source.knows_finished_episodes() {
            return Err(Error::PlaybackUnknown {
                mode: podcast.mode.as_str(),
                show: podcast.name.clone().unwrap_or_else(|| podcast.show.clone()),
            });
        }

        let show = resolve_show(source, &podcast.show, podcast.name.as_deref(), market)?;
        let found = match podcast.mode {
            EpisodeMode::Newest => {
                let newest = newest_episodes(source, &show, podcast.episodes, market)?;
                if newest.is_empty() {
                    notes.push(format!("No episodes found for {}.", show.name));
                }
                // The newest episodes, but not the ones already heard.
                let mut unheard = Vec::with_capacity(newest.len());
                for episode in newest {
                    if !keep.contains(&episode.uri) && was_heard(source, &episode, market)? {
                        notes.push(format!(
                            "Left out \"{}\" from {}: you have already heard it.",
                            episode.name, show.name
                        ));
                    } else {
                        unheard.push(episode);
                    }
                }
                unheard
            }
            EpisodeMode::OldestUnplayed => oldest_unplayed(source, &show, podcast, market, notes)?,
            EpisodeMode::AlternateIfFinished => {
                newest_unfinished(source, show, podcast, market, notes)?
            }
        };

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

/// Whether the user has heard `episode` to the end. False when the login
/// cannot tell.
///
/// A show's episode list does not always know what was heard: the app can
/// say "Finished" while the list says otherwise. So an episode that looks
/// unheard there is read again by itself, which gives the app's answer.
fn was_heard(source: &mut impl Source, episode: &Episode, market: Option<&str>) -> Result<bool> {
    if !source.knows_finished_episodes() {
        return Ok(false);
    }
    Ok(heard(episode) == Heard::Fully
        || heard(&source.episode(&episode.uri, market)?) == Heard::Fully)
}

/// The show a setting refers to. A name given in the settings saves the
/// request that would look it up.
fn resolve_show(
    source: &mut impl Source,
    show: &str,
    name: Option<&str>,
    market: Option<&str>,
) -> Result<Show> {
    match name {
        Some(name) => Ok(Show {
            id: spotify_id(show, "show")?,
            name: name.to_string(),
            ..Show::default()
        }),
        None => Ok(source.show(show, market)?),
    }
}

/// The oldest episodes the user has not finished, oldest first: the next
/// ones to hear when working through a show in order.
///
/// Looks through the newest `scan_limit` episodes, a page at a time. When
/// every one of them is finished, the newest are used instead.
fn oldest_unplayed(
    source: &mut impl Source,
    show: &Show,
    podcast: &PodcastConfig,
    market: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<Vec<Episode>> {
    let scan_limit = usize::from(podcast.scan_limit);
    let mut unfinished = Vec::new();
    let mut scanned = 0;

    while scanned < scan_limit {
        let page_size = (scan_limit - scanned).min(usize::from(EPISODES_LIMIT_MAX));
        // `page_size` is at most 50, so it fits the smaller type.
        let limit = u8::try_from(page_size).unwrap_or(EPISODES_LIMIT_MAX);
        let page = source.show_episodes(show, limit, scanned, market)?;

        let received = page.len();
        unfinished.extend(page.into_iter().filter(|episode| !episode.finished));
        scanned += received;
        if received < page_size {
            break; // That was the last page: the show has no more episodes.
        }
    }

    if unfinished.is_empty() {
        notes.push(format!(
            "Every episode of {} that was checked is finished; using the newest.",
            show.name
        ));
        return Ok(newest_episodes(source, show, podcast.episodes, market)?);
    }

    // Spotify lists the newest first, so the oldest are at the end.
    let wanted = usize::from(podcast.episodes).min(unfinished.len());
    let mut oldest = unfinished.split_off(unfinished.len() - wanted);
    oldest.reverse();
    Ok(oldest)
}

/// The newest episode of the show unless the user has finished it; in that
/// case the newest episode of the first alternate show that they have not
/// finished. Nothing, with a note, when all of them are finished.
fn newest_unfinished(
    source: &mut impl Source,
    show: Show,
    podcast: &PodcastConfig,
    market: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<Vec<Episode>> {
    let main_name = show.name.clone();

    if let Some(episode) = newest_if_unfinished(source, &show, market)? {
        return Ok(vec![episode]);
    }
    for alternate in &podcast.alternates {
        // Resolved only now, so a lookup is spent on an alternate only when
        // the shows before it had nothing.
        let show = resolve_show(source, &alternate.show, alternate.name.as_deref(), market)?;
        if let Some(episode) = newest_if_unfinished(source, &show, market)? {
            return Ok(vec![episode]);
        }
    }

    notes.push(format!(
        "Nothing unfinished from {main_name} or its alternates; it is left out this time."
    ));
    Ok(Vec::new())
}

/// The show's newest episode, unless there is none or it is finished.
fn newest_if_unfinished(
    source: &mut impl Source,
    show: &Show,
    market: Option<&str>,
) -> Result<Option<Episode>> {
    match newest_episodes(source, show, 1, market)?.into_iter().next() {
        Some(episode) if !was_heard(source, &episode, market)? => Ok(Some(episode)),
        _ => Ok(None),
    }
}

/// Fetches songs from every source that has a share and chooses among them.
/// `earlier` are the songs of the last drives, newest last, which are used
/// only when there is nothing else.
fn gather_music(
    source: &mut impl Source,
    settings: &DailyDriveConfig,
    market: Option<&str>,
    earlier: &[Vec<String>],
    rng: &mut Rng,
    notes: &mut Vec<String>,
) -> Result<Vec<Track>> {
    if settings.songs == 0 {
        return Ok(Vec::new());
    }
    let music = &settings.music;
    // A source without weight is not asked at all.
    let [top_weight, playlist_weight, genre_weight] = music.weights();
    let mut pools = Pools::default();

    if top_weight > 0 {
        // `top_tracks` is how many to choose from, but never fewer than a
        // few times the songs asked for, so that the choice changes daily.
        let pool = music
            .top_tracks
            .max(settings.songs.saturating_mul(POOL_PER_SONG));
        let range = music.top_tracks_range;
        pools.top_tracks = source.top_tracks(range, pool)?;
        // The last four weeks may hold fewer songs than that. The last six
        // months make up the rest; repeats are dropped when choosing.
        if range == TimeRange::Short && pools.top_tracks.len() < pool {
            let more = source.top_tracks(TimeRange::Medium, pool)?;
            pools.top_tracks.extend(more);
        }
    }
    if playlist_weight > 0 {
        for playlist in &music.playlists {
            pools.playlists.extend(source.playlist_tracks(playlist)?);
        }
    }
    if genre_weight > 0 {
        for genre in &music.genres {
            // Quotes keep a genre of several words together: `genre:"indie pop"`.
            let query = format!("genre:\"{}\"", genre.trim().replace('"', ""));
            pools
                .genres
                .extend(source.search_tracks(&query, SEARCH_LIMIT_MAX, market)?);
        }
    }

    // How recently each song was in a drive: higher is more recent.
    let mut recent = HashMap::new();
    for (age, songs) in earlier.iter().enumerate() {
        for uri in songs {
            recent.insert(uri.clone(), age + 1);
        }
    }
    let tracks = select_music(
        pools,
        music.weights(),
        settings.songs,
        settings.shuffle,
        &recent,
        rng,
    );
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

    const OTHER_SHOW: &str = "6z4NLXyHPga1UmSJsPK7G1";
    const THIRD_SHOW: &str = "3IM0lmZxpFAY7CwMuv9H4g";

    /// Stands in for Spotify: answers from simple rules and writes down
    /// every call, so a test can check what was asked.
    ///
    /// Every show has 120 episodes. Episode 1 is the newest; its URI is the
    /// show's name followed by `/e1`.
    #[derive(Default)]
    struct FakeSpotify {
        calls: Vec<String>,
        /// How many top tracks the user has. Fewer may be returned than asked.
        top_tracks_available: usize,
        /// Shows that have no episodes at the moment.
        silent_shows: Vec<&'static str>,
        /// Shows Spotify does not know.
        unknown_shows: Vec<&'static str>,
        /// Whether there is a login that lets Spotify say what was heard.
        knows_finished: bool,
        /// URIs of the episodes the user has finished.
        finished: Vec<String>,
        /// The shows the user follows, by ID.
        followed: Vec<&'static str>,
        /// The day (since 1970) every show's newest episode came out. Without
        /// it, episodes have no release date.
        newest_day: Option<i64>,
        /// What Spotify lists as recently played.
        plays: Vec<scaletta_core::Play>,
        /// Whether every show's newest episode is hidden from apps, as
        /// Spotify does for some: it lists `null` in its place.
        hidden_newest: bool,
        /// Episodes the user got 10 minutes into, read one by one.
        started: Vec<&'static str>,
        /// Permissions the login lacks, such as `user-read-recently-played`.
        lacking: Vec<&'static str>,
        /// Episodes that look unheard in their show's list but are finished
        /// when read alone, as Spotify sometimes answers.
        heard_alone: Vec<String>,
    }

    const EPISODES_PER_SHOW: usize = 120;
    /// The time of every planned run: 10 December 2026, at noon.
    const NOW: u64 = 1_796_904_000;
    const TODAY: i64 = 20_797;

    /// A play of `uri` from `context`, `minutes` after the last drive was
    /// written (at `NOW` minus a day).
    fn play(uri: &str, context: &str, minutes: i64) -> scaletta_core::Play {
        let written_ms = (i64::try_from(NOW).unwrap() - 86_400) * 1000;
        let at = written_ms + minutes * 60_000;
        let (year, month, day) = scaletta_core::civil_from_days(at.div_euclid(86_400_000));
        let seconds = at.rem_euclid(86_400_000) / 1000;
        scaletta_core::Play {
            played_at: format!(
                "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60
            ),
            track: Track {
                uri: uri.to_string(),
                name: uri.to_string(),
                artists: vec![],
                isrc: None,
            },
            album: None,
            duration_ms: 1,
            context_uri: Some(context.to_string()),
        }
    }

    /// Yesterday's drive: an episode, nine songs.
    fn yesterday() -> State {
        let mut state = state_with(&[]);
        state.music_chosen_at = NOW - 86_400;
        state.item_uris = std::iter::once("spotify:episode:y".to_string())
            .chain((1..=9).map(|n| format!("song{n}")))
            .collect();
        state
    }

    #[test]
    fn the_playlist_shrinks_when_the_user_stops_early() {
        let here = format!("spotify:playlist:{PLAYLIST}");
        let mut spotify = FakeSpotify {
            top_tracks_available: 100,
            started: vec!["spotify:episode:y"],
            plays: vec![
                play("song2", &here, 40),
                play("song1", &here, 35),
                // Not from this playlist, or before it was written: ignored.
                play("song8", "spotify:playlist:other", 50),
                play("song9", &here, -10),
            ],
            ..listener(&[])
        };
        let settings = parse(&format!("playlist = \"{PLAYLIST}\"\nshuffle = false")).unwrap();
        let result = plan(
            &mut spotify,
            &settings,
            None,
            &mut Rng::with_seed(1),
            Some(&yesterday()),
            NOW,
        )
        .unwrap();

        // Got to item 3 of 10: well short, so down to half (the least).
        assert_eq!(result.uses.len(), 1);
        assert_eq!(result.uses[0].reached, 3);
        assert_eq!(result.uses[0].episodes_heard, 1);
        assert_eq!(result.length_factor, 0.5);
        assert_eq!(result.track_count(), 10);
        let report = result.length_report.join("\n");
        assert!(report.contains("you got to item 3 of 10"), "{report}");
        assert!(report.contains("10 songs"), "{report}");

        // Written to the state, and kept by a refresh.
        let state = State::after_full_run(&result, NOW);
        assert_eq!(state.length_factor, 0.5);
        assert_eq!(state.item_uris.len(), result.items.len());
    }

    #[test]
    fn the_length_is_left_alone_without_a_login_or_when_switched_off() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 100,
            ..FakeSpotify::default()
        };
        let mut previous = yesterday();
        previous.length_factor = 1.5;
        let settings = parse(&format!("playlist = \"{PLAYLIST}\"\nsongs = 10")).unwrap();
        let result = plan(
            &mut spotify,
            &settings,
            None,
            &mut Rng::with_seed(1),
            Some(&previous),
            NOW,
        )
        .unwrap();
        // No login: nothing measured, but the length learned so far holds.
        assert!(!spotify.calls.contains(&"recently played".to_string()));
        assert_eq!(result.track_count(), 15);

        let mut spotify = FakeSpotify {
            top_tracks_available: 100,
            ..listener(&[])
        };
        let settings = parse(&format!(
            "playlist = \"{PLAYLIST}\"\nsongs = 10\nadapt_length = false"
        ))
        .unwrap();
        let result = plan(
            &mut spotify,
            &settings,
            None,
            &mut Rng::with_seed(1),
            Some(&previous),
            NOW,
        )
        .unwrap();
        assert!(!spotify.calls.contains(&"recently played".to_string()));
        assert_eq!(result.track_count(), 10);
    }

    #[test]
    fn a_login_without_recently_played_keeps_the_length_and_says_why() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 100,
            lacking: vec![SCOPE_RECENTLY_PLAYED],
            ..listener(&[])
        };
        let mut previous = yesterday();
        previous.length_factor = 1.5;
        let settings = parse(&format!("playlist = \"{PLAYLIST}\"\nsongs = 10")).unwrap();
        let result = plan(
            &mut spotify,
            &settings,
            None,
            &mut Rng::with_seed(1),
            Some(&previous),
            NOW,
        )
        .unwrap();
        assert!(!spotify.calls.contains(&"recently played".to_string()));
        assert_eq!(result.track_count(), 15);
        assert_eq!(result.uses, previous.uses);
        let notes = result.notes.join("\n");
        assert!(notes.contains("`user-read-recently-played`"), "{notes}");
        assert!(notes.contains("scaletta auth login"), "{notes}");
    }

    #[test]
    fn the_test_clock_is_on_the_day_it_says() {
        assert_eq!(TODAY, scaletta_core::days_from_civil(2026, 12, 10));
        assert_eq!(NOW / 86_400, 20_797);
    }

    /// A fake logged in so that finished episodes are known, with the given
    /// ones finished.
    fn listener(finished: &[&str]) -> FakeSpotify {
        FakeSpotify {
            knows_finished: true,
            finished: finished.iter().map(|uri| uri.to_string()).collect(),
            ..FakeSpotify::default()
        }
    }

    fn numbered(prefix: &str, count: usize) -> Vec<Track> {
        (1..=count)
            .map(|n| Track {
                uri: format!("{prefix}{n}"),
                name: format!("Song {prefix}{n}"),
                artists: vec![],
                isrc: None,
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
                ..Show::default()
            })
        }

        fn show_episodes(
            &mut self,
            show: &Show,
            limit: u8,
            offset: usize,
            market: Option<&str>,
        ) -> scaletta_core::Result<Vec<Episode>> {
            self.calls
                .push(format!("episodes {} {limit} +{offset} {market:?}", show.id));
            if self.silent_shows.contains(&show.id.as_str()) {
                return Ok(Vec::new());
            }
            let last = (offset + usize::from(limit)).min(EPISODES_PER_SHOW);
            let hidden_newest = self.hidden_newest;
            Ok((offset + 1..=last)
                // The client leaves out what Spotify lists as `null`.
                .filter(|n| !(hidden_newest && *n == 1))
                .map(|n| {
                    let uri = format!("{}/e{n}", show.name);
                    // Episode 1 came out on `newest_day`, each older one a
                    // day before.
                    let released_day = self
                        .newest_day
                        .map(|day| day + 1 - i64::try_from(n).unwrap_or(0));
                    Episode {
                        finished: self.finished.contains(&uri),
                        uri,
                        name: format!("Episode {n}"),
                        show: show.name.clone(),
                        duration_ms: 15 * 60 * 1000,
                        released_day,
                        resume_position_ms: 0,
                    }
                })
                .collect())
        }

        fn knows_finished_episodes(&self) -> bool {
            self.knows_finished
        }

        fn has_permission(&self, scope: &str) -> bool {
            !self.lacking.contains(&scope)
        }

        fn episode(&mut self, uri: &str, _: Option<&str>) -> scaletta_core::Result<Episode> {
            self.calls.push(format!("episode {uri}"));
            let started = self.started.contains(&uri);
            Ok(Episode {
                uri: uri.to_string(),
                finished: self
                    .finished
                    .iter()
                    .chain(&self.heard_alone)
                    .any(|done| done == uri),
                duration_ms: 30 * 60 * 1000,
                resume_position_ms: if started { 10 * 60 * 1000 } else { 0 },
                ..Episode::default()
            })
        }

        fn recently_played(&mut self) -> scaletta_core::Result<Vec<scaletta_core::Play>> {
            self.calls.push("recently played".to_string());
            Ok(self.plays.clone())
        }

        fn followed_shows(&mut self) -> scaletta_core::Result<Vec<Show>> {
            self.calls.push("followed".to_string());
            Ok(self
                .followed
                .iter()
                .map(|id| Show {
                    id: id.to_string(),
                    name: format!("Followed {id}"),
                    ..Show::default()
                })
                .collect())
        }

        fn search_shows(
            &mut self,
            query: &str,
            _limit: u8,
            _market: Option<&str>,
        ) -> scaletta_core::Result<Vec<Show>> {
            self.calls.push(format!("search shows {query}"));
            Ok(Vec::new())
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
        plan(
            spotify,
            &settings,
            Some("IT"),
            &mut Rng::with_seed(1),
            None,
            NOW,
        )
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
                "top1".to_string(),
                "top2".to_string(),
                format!("{looked_up}/e1"),
                "top3".to_string(),
                "top4".to_string(),
                format!("{looked_up}/e2"),
            ]
        );
        assert_eq!(result.episode_count(), 3);
        assert_eq!(result.track_count(), 4);
        assert!(result.notes.is_empty(), "{:?}", result.notes);

        // The named show is not looked up; the market is passed along.
        assert_eq!(
            spotify.calls,
            [
                format!("episodes {SHOW} 6 +0 Some(\"IT\")"),
                format!("show {OTHER_SHOW} Some(\"IT\")"),
                format!("episodes {OTHER_SHOW} 7 +0 Some(\"IT\")"),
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
    fn top_tracks_and_playlists_share_the_songs_equally_by_default() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 50,
            ..FakeSpotify::default()
        };
        let result = run(
            &mut spotify,
            &format!(
                "songs = 5\n[music]\nplaylists = [\"{PLAYLIST}\"]\ntop_tracks = 10\ntop_tracks_range = \"long\""
            ),
        )
        .unwrap();

        // Five songs between two sources: three and two.
        assert_eq!(uris(&result), ["top1", "top2", "top3", "list1", "list2"]);
        assert_eq!(
            spotify.calls,
            // Three to choose from for each song wanted, more than the 10 set.
            ["top long 15".to_string(), format!("playlist {PLAYLIST}")]
        );
    }

    #[test]
    fn shares_decide_how_many_songs_each_source_gives() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 50,
            ..FakeSpotify::default()
        };
        let result = run(
            &mut spotify,
            &format!(
                "songs = 10\n[music]\nplaylists = [\"{PLAYLIST}\"]\ngenres = [\"jazz\"]\n\
                 [music.shares]\ntop_tracks = 60\nplaylists = 10\ngenres = 30"
            ),
        )
        .unwrap();

        let from = |prefix: &str| {
            uris(&result)
                .iter()
                .filter(|uri| uri.starts_with(prefix))
                .count()
        };
        assert_eq!((from("top"), from("list"), from("genre")), (6, 1, 3));
    }

    #[test]
    fn a_source_with_no_share_is_not_asked() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 50,
            ..FakeSpotify::default()
        };
        let result = run(
            &mut spotify,
            &format!(
                "songs = 4\n[music]\nplaylists = [\"{PLAYLIST}\"]\ngenres = [\"jazz\"]\n\
                 [music.shares]\ntop_tracks = 1\ngenres = 1"
            ),
        )
        .unwrap();

        assert_eq!(result.track_count(), 4);
        assert!(
            !spotify
                .calls
                .iter()
                .any(|call| call.starts_with("playlist")),
            "{:?}",
            spotify.calls
        );
    }

    #[test]
    fn switched_off_sources_are_not_asked() {
        let mut spotify = FakeSpotify::default();
        let table = format!("songs = 0\n[[podcasts]]\nshow = \"{SHOW}\"\nname = \"News\"");
        let result = run(&mut spotify, &table).unwrap();

        assert_eq!(uris(&result), ["News/e1"]);
        assert_eq!(
            spotify.calls,
            [format!("episodes {SHOW} 6 +0 Some(\"IT\")")]
        );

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

    /// One show named "Talk" in the given mode, and no music.
    fn talk(extra: &str) -> String {
        format!("songs = 0\n[[podcasts]]\nshow = \"{SHOW}\"\nname = \"Talk\"\n{extra}")
    }

    #[test]
    fn oldest_unplayed_takes_the_oldest_unfinished_episodes_oldest_first() {
        // Of the ten newest, the three oldest (8, 9, 10) and number 2 are done.
        let mut spotify = listener(&["Talk/e2", "Talk/e8", "Talk/e9", "Talk/e10"]);
        let table = talk("mode = \"oldest_unplayed\"\nscan_limit = 10\nepisodes = 2");
        let result = run(&mut spotify, &table).unwrap();

        // The oldest unfinished are 7 and 6, and 7 is to be heard first.
        assert_eq!(uris(&result), ["Talk/e7", "Talk/e6"]);
        assert!(result.notes.is_empty(), "{:?}", result.notes);
        assert_eq!(
            spotify.calls,
            [format!("episodes {SHOW} 10 +0 Some(\"IT\")")]
        );
    }

    #[test]
    fn oldest_unplayed_scans_back_a_page_at_a_time() {
        let mut spotify = listener(&[]);
        let table = talk("mode = \"oldest_unplayed\"\nscan_limit = 70");
        let result = run(&mut spotify, &table).unwrap();

        // Nothing is finished, so the oldest of the 70 scanned is next.
        assert_eq!(uris(&result), ["Talk/e70"]);
        assert_eq!(
            spotify.calls,
            [
                format!("episodes {SHOW} 50 +0 Some(\"IT\")"),
                format!("episodes {SHOW} 20 +50 Some(\"IT\")"),
            ]
        );
    }

    #[test]
    fn oldest_unplayed_stops_at_the_end_of_the_show() {
        // The show has 120 episodes; asking for 300 ends on a short page.
        let mut spotify = listener(&[]);
        let table = talk("mode = \"oldest_unplayed\"\nscan_limit = 300");
        let result = run(&mut spotify, &table).unwrap();

        assert_eq!(uris(&result), ["Talk/e120"]);
        assert_eq!(spotify.calls.len(), 3, "{:?}", spotify.calls);
    }

    #[test]
    fn oldest_unplayed_falls_back_to_the_newest_when_all_are_finished() {
        let mut spotify = listener(&["Talk/e1", "Talk/e2", "Talk/e3"]);
        let table = talk("mode = \"oldest_unplayed\"\nscan_limit = 3");
        let result = run(&mut spotify, &table).unwrap();

        assert_eq!(uris(&result), ["Talk/e1"]);
        assert_eq!(
            result.notes,
            ["Every episode of Talk that was checked is finished; using the newest."]
        );
    }

    fn with_alternates() -> String {
        talk(&format!(
            "mode = \"alternate_if_finished\"\n\
             alternates = [{{ show = \"{OTHER_SHOW}\", name = \"Second\" }}, {{ show = \"{THIRD_SHOW}\" }}]"
        ))
    }

    #[test]
    fn alternates_are_left_alone_while_the_newest_episode_is_unheard() {
        let mut spotify = listener(&[]);
        let result = run(&mut spotify, &with_alternates()).unwrap();

        assert_eq!(uris(&result), ["Talk/e1"]);
        // The episode is read alone too, to be sure it was not heard.
        assert_eq!(
            spotify.calls,
            [
                format!("episodes {SHOW} 6 +0 Some(\"IT\")"),
                "episode Talk/e1".to_string(),
            ]
        );
    }

    #[test]
    fn a_finished_newest_episode_hands_over_to_the_first_alternate_with_something_new() {
        let third = format!("Looked-up {THIRD_SHOW}");
        // The main show and the first alternate are both heard.
        let mut spotify = listener(&["Talk/e1", "Second/e1"]);
        let result = run(&mut spotify, &with_alternates()).unwrap();

        assert_eq!(uris(&result), [format!("{third}/e1")]);
        assert!(result.notes.is_empty(), "{:?}", result.notes);
        // The unnamed alternate is looked up only once it is needed.
        assert_eq!(
            spotify.calls,
            [
                format!("episodes {SHOW} 6 +0 Some(\"IT\")"),
                format!("episodes {OTHER_SHOW} 6 +0 Some(\"IT\")"),
                format!("show {THIRD_SHOW} Some(\"IT\")"),
                format!("episodes {THIRD_SHOW} 6 +0 Some(\"IT\")"),
                format!("episode {third}/e1"),
            ]
        );
    }

    #[test]
    fn a_newest_episode_heard_in_the_app_is_left_out() {
        // The show's list says unheard; read alone, the episode is finished.
        let mut spotify = FakeSpotify {
            top_tracks_available: 50,
            ..listener(&[])
        };
        spotify.heard_alone = vec!["News/e1".to_string()];
        let table = format!(
            "songs = 2\n[[podcasts]]\nshow = \"{SHOW}\"\nname = \"News\"\npinned = true\n\
             [[podcasts]]\nshow = \"{OTHER_SHOW}\"\nname = \"Talk\""
        );
        let result = run(&mut spotify, &table).unwrap();
        assert_eq!(result.episode_uris(), ["Talk/e1"]);
        let notes = result.notes.join("\n");
        assert!(
            notes.contains("Left out \"Episode 1\" from News"),
            "{notes}"
        );

        // A refresh keeps it while it is still in the playlist.
        let previous = state_with(&["News/e1", "Talk/e1"]);
        let outcome = refresh(&mut spotify, &table, &previous).unwrap();
        assert!(matches!(outcome, Refresh::Unchanged { .. }), "{outcome:?}");
    }

    #[test]
    fn a_show_is_left_out_when_it_and_its_alternates_are_all_heard() {
        let third = format!("Looked-up {THIRD_SHOW}/e1");
        let mut spotify = listener(&["Talk/e1", "Second/e1", &third]);
        spotify.top_tracks_available = 5;
        let table = with_alternates().replace("songs = 0", "songs = 2");
        let result = run(&mut spotify, &table).unwrap();

        assert_eq!(uris(&result), ["top1", "top2"]);
        assert_eq!(
            result.notes,
            ["Nothing unfinished from Talk or its alternates; it is left out this time."]
        );
    }

    #[test]
    fn modes_that_depend_on_what_was_heard_need_a_login_that_tells() {
        for mode in ["oldest_unplayed", "alternate_if_finished"] {
            // The default fake has no such login.
            let mut spotify = FakeSpotify::default();
            let error = run(&mut spotify, &talk(&format!("mode = \"{mode}\""))).unwrap_err();

            assert!(
                matches!(error, Error::PlaybackUnknown { .. }),
                "{mode}: {error}"
            );
            let message = error.to_string();
            assert!(
                message.contains(mode) && message.contains("Talk"),
                "{message}"
            );
            assert!(message.contains("scaletta auth login"), "{message}");
            // Nothing was fetched on a guess.
            assert!(spotify.calls.is_empty(), "{:?}", spotify.calls);
        }
    }

    #[test]
    fn the_description_says_what_the_playlist_holds_and_when() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 5,
            ..FakeSpotify::default()
        };
        let table = format!("songs = 3\n[[podcasts]]\nshow = \"{SHOW}\"\nname = \"News\"");
        let result = run(&mut spotify, &table).unwrap();

        // 1,796,756,651 seconds after 1970 is 2026-12-08 19:04 UTC.
        assert_eq!(
            result.description(false, 1_796_756_651),
            "3 songs and 1 episodes. Rebuilt by scaletta on 2026-12-08 19:04 UTC."
        );
        assert_eq!(
            result.description(true, 1_796_756_651),
            "3 songs and 1 episodes. Podcasts refreshed by scaletta on 2026-12-08 19:04 UTC."
        );
    }

    /// The state a full run would have left: `episodes` in the playlist and
    /// two saved songs.
    fn state_with(episodes: &[&str]) -> State {
        State {
            episode_uris: episodes.iter().map(|uri| uri.to_string()).collect(),
            tracks: vec![crate::state::tests::track(1), crate::state::tests::track(2)],
            updated_at: 100,
            music_chosen_at: 100,
            rotation: None,
            item_uris: Vec::new(),
            uses: Vec::new(),
            length_factor: 1.0,
            recent_songs: Vec::new(),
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
    fn says_why_the_playlist_does_not_look_like_its_pattern() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 2,
            ..FakeSpotify::default()
        };
        let shows: String = [SHOW, OTHER_SHOW, THIRD_SHOW]
            .iter()
            .map(|show| format!("[[podcasts]]\nshow = \"{show}\"\nname = \"{show}\"\n"))
            .collect();
        let pinned = format!(
            "[[podcasts]]\nshow = \"{SHOW}\"\nname = \"A\"\npinned = true\n\
             [[podcasts]]\nshow = \"{OTHER_SHOW}\"\nname = \"B\"\npinned = true\n"
        );
        // Pinned A, then M M (songs gone), then the rest back to back.
        let result = run(
            &mut spotify,
            &format!("songs = 2\npattern = \"PMM\"\n{pinned}{shows}"),
        )
        .unwrap();

        let notes = result.notes.join("\n");
        assert!(!notes.contains("pinned"), "{notes}");
        let order: Vec<String> = uris(&result);
        assert_eq!(order[..4], ["A/e1", "top1", "top2", "B/e1"]);
        assert_eq!(order.len(), 7);
        assert!(
            notes.contains("the last 4 episodes play one after another"),
            "{notes}"
        );
    }

    #[test]
    fn an_episode_hidden_at_the_top_of_a_show_does_not_hide_the_rest() {
        // Spotify answered The Essential's newest episode with `[null]`.
        let mut spotify = FakeSpotify {
            hidden_newest: true,
            ..FakeSpotify::default()
        };
        let result = run(
            &mut spotify,
            &format!("songs = 0\n[[podcasts]]\nshow = \"{SHOW}\"\nname = \"News\""),
        )
        .unwrap();

        assert_eq!(uris(&result), ["News/e2"]);
        assert!(result.notes.is_empty(), "{:?}", result.notes);
    }

    #[test]
    fn top_tracks_are_chosen_from_a_few_times_the_songs_asked_for() {
        let mut spotify = FakeSpotify {
            top_tracks_available: 100,
            ..FakeSpotify::default()
        };
        let result = run(&mut spotify, "songs = 50").unwrap();

        assert_eq!(result.track_count(), 50);
        // The last four weeks have only 100; the last six months add more.
        assert_eq!(spotify.calls, ["top short 150", "top medium 150"]);
        assert!(result.notes.is_empty(), "{:?}", result.notes);
    }

    #[test]
    fn the_songs_change_from_one_drive_to_the_next() {
        let settings = parse(&format!("playlist = \"{PLAYLIST}\"\nsongs = 20")).unwrap();
        let mut previous: Option<State> = None;
        let mut drives: Vec<HashSet<String>> = Vec::new();
        for day in 0..4 {
            let mut spotify = FakeSpotify {
                top_tracks_available: 60,
                ..FakeSpotify::default()
            };
            let result = plan(
                &mut spotify,
                &settings,
                None,
                &mut Rng::with_seed(day),
                previous.as_ref(),
                NOW,
            )
            .unwrap();
            assert_eq!(result.track_count(), 20);
            assert!(result.recent_songs.len() <= SONG_MEMORY);
            drives.push(result.tracks().into_iter().map(|t| t.uri).collect());
            previous = Some(State::after_full_run(&result, NOW));
        }
        // 60 songs, 20 a day: three days without a repeat, then the first
        // day's songs come back.
        assert!(drives[0].is_disjoint(&drives[1]));
        assert!(drives[1].is_disjoint(&drives[2]));
        assert!(drives[0].is_disjoint(&drives[2]));
        assert_eq!(drives[3], drives[0]);
    }

    #[test]
    fn the_rotation_adds_followed_shows_after_the_listed_ones() {
        let mut spotify = FakeSpotify {
            followed: vec![SHOW, THIRD_SHOW],
            newest_day: Some(TODAY),
            ..listener(&[])
        };
        let result = run(
            &mut spotify,
            &format!(
                "songs = 0\n[[podcasts]]\nshow = \"{OTHER_SHOW}\"\nname = \"Talk\"\n\
                 [[podcasts]]\nshow = \"{SHOW}\"\nname = \"News\"\n\
                 [rotation]\ndiscover_per_week = 0"
            ),
        )
        .unwrap();

        // SHOW is listed, so only THIRD_SHOW is the rotation's to choose.
        assert_eq!(
            uris(&result),
            ["Talk/e1", "News/e1", &format!("Followed {THIRD_SHOW}/e1")]
        );
        let rotation = result.rotation.unwrap();
        assert_eq!(rotation.shows.keys().collect::<Vec<_>>(), [THIRD_SHOW]);
        assert!(
            result
                .rotation_report
                .iter()
                .any(|line| line.contains("tier A"))
        );
    }

    #[test]
    fn the_rotation_needs_a_login_that_says_what_was_heard() {
        let mut spotify = FakeSpotify::default();
        let error = run(&mut spotify, "[rotation]").unwrap_err();
        assert!(matches!(error, Error::RotationNeedsLogin));
    }

    #[test]
    fn a_refresh_keeps_the_rotations_picks() {
        let mut spotify = FakeSpotify::default();
        let mut previous = state_with(&["News/e2", "Talk/e2"]);
        previous.rotation = Some(crate::rotation::RotationState {
            episodes: vec![Episode {
                uri: "Picked/e1".to_string(),
                ..Episode::default()
            }],
            ..Default::default()
        });

        let Refresh::Changed(plan) = refresh(&mut spotify, &two_shows(), &previous).unwrap() else {
            panic!("the newer episodes should be swapped in");
        };
        assert_eq!(plan.episode_uris(), ["News/e1", "Talk/e1", "Picked/e1"]);
        assert_eq!(plan.rotation, previous.rotation);
        assert!(!spotify.calls.contains(&"followed".to_string()));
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

        assert_eq!(uris(&result), ["News/e1", "saved1", "Talk/e1", "saved2"]);
        // Only the shows were asked; no music was fetched.
        assert_eq!(
            spotify.calls,
            [
                format!("episodes {OTHER_SHOW} 6 +0 Some(\"IT\")"),
                format!("episodes {SHOW} 6 +0 Some(\"IT\")"),
            ]
        );
        // What gets remembered next: the new episodes, the same songs.
        let next = State::after_refresh(&result, &previous, 900);
        assert_eq!(next.episode_uris, ["News/e1", "Talk/e1"]);
        assert_eq!(next.tracks, previous.tracks);
        assert_eq!(next.music_chosen_at, 100);
    }

    #[test]
    fn refresh_follows_the_episode_modes_too() {
        // The listener has finished Talk's newest since the last update.
        let mut spotify = listener(&["Talk/e1"]);
        let previous = state_with(&["Talk/e1"]);
        let table = format!(
            "[[podcasts]]\nshow = \"{SHOW}\"\nname = \"Talk\"\nmode = \"alternate_if_finished\"\n\
             alternates = [{{ show = \"{OTHER_SHOW}\", name = \"Second\" }}]"
        );

        let outcome = refresh(&mut spotify, &table, &previous).unwrap();
        let Refresh::Changed(result) = outcome else {
            panic!("expected a new plan, got {outcome:?}");
        };
        assert_eq!(result.episode_uris(), ["Second/e1"]);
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
