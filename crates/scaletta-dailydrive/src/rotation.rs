//! The podcast rotation: which of the podcasts the user follows go into
//! today's drive.
//!
//! Spotify does not say when someone listened to an episode, only how far
//! they got. So the rotation looks at each show's recent episodes and scores
//! the show by how much of them was heard:
//!
//! - a show the user hears most of is a **regular** and goes in whenever it
//!   has an episode they have not heard;
//! - a show they dip into is an **occasional** and takes turns, resting a
//!   few days after each appearance;
//! - a show they never touch is **dormant** and gets a retry every few
//!   weeks, in case their taste changed.
//!
//! The episodes put in the drive teach it too: an offered episode left
//! untouched counts against its show. Podcasts the user does not follow can
//! be tried a couple of times a week ("discovery"); see [`discover`].
//!
//! Everything is limited by a time budget, so the drive does not turn into
//! an afternoon of talk.

use std::collections::{BTreeMap, HashSet};

use scaletta_core::{Episode, SEARCH_LIMIT_MAX, Show, spotify_id};
use serde::{Deserialize, Serialize};

use crate::config::RotationConfig;
use crate::error::{Error, Result};
use crate::source::Source;

/// How many of a show's newest episodes are looked at.
const RECENT_EPISODES: u8 = 10;
/// An episode counts as heard from this share of its length on.
const HEARD_SHARE: f64 = 0.8;
/// Listening this long, without getting to the end, counts as sampling it.
const SAMPLED_MS: u64 = 2 * 60 * 1000;
/// What a sampled episode is worth, next to 1 for one heard.
const SAMPLED_WORTH: f64 = 0.4;
/// How much a new look at a show moves its score. The rest is the old score,
/// so one odd week does not change a show's standing at once.
const NEW_LOOK_WEIGHT: f64 = 0.4;
/// Scores from here up make a regular.
const REGULAR_SCORE: f64 = 0.5;
/// Scores from here up, below a regular, make an occasional.
const OCCASIONAL_SCORE: f64 = 0.15;
/// Days an occasional rests after appearing.
const OCCASIONAL_REST_DAYS: i64 = 3;
/// Days before a dormant show is tried again.
const DORMANT_RETRY_DAYS: i64 = 21;
/// After this many offered episodes in a row were left untouched, a show
/// drops a tier, and a discovered show is dropped altogether.
const IGNORED_LIMIT: u8 = 2;
/// How many publishers of favourite shows are searched for more shows.
const PUBLISHERS_SEARCHED: usize = 3;
/// How many discovered shows are looked at before giving up for the day.
const DISCOVERY_LOOKUPS: usize = 3;
/// Assumed length of an episode Spotify gave no length for.
const UNKNOWN_LENGTH_MS: u64 = 30 * 60 * 1000;

/// What the rotation remembers between runs, kept in the state file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RotationState {
    /// The episodes the rotation chose on the last full run, in playlist
    /// order. A podcast refresh keeps them.
    #[serde(default)]
    pub episodes: Vec<Episode>,
    /// What is known about each show, by its Spotify ID.
    #[serde(default)]
    pub shows: BTreeMap<String, ShowMemory>,
    /// The days (since 1970) a podcast the user does not follow was tried.
    #[serde(default)]
    pub discovered_days: Vec<i64>,
}

/// What the rotation remembers about one show.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ShowMemory {
    pub name: String,
    /// From 0 (never heard) to 1 (everything heard). Absent until the show
    /// has an episode old enough to judge by.
    #[serde(default)]
    pub score: Option<f64>,
    /// The last day (since 1970) the show was in the drive.
    #[serde(default)]
    pub last_included_day: Option<i64>,
    /// The episode the last drive offered from this show, until the next run
    /// has looked at whether it was heard.
    #[serde(default)]
    pub offered: Option<String>,
    /// Offered episodes in a row that were left untouched.
    #[serde(default)]
    pub ignored_offers: u8,
    /// Found by discovery; the user does not follow it.
    #[serde(default)]
    pub discovered: bool,
    /// A discovered show the user did not take to. It is not tried again.
    #[serde(default)]
    pub dropped: bool,
}

/// How often a show comes up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Regular,
    Occasional,
    Dormant,
}

impl Tier {
    fn from_score(score: Option<f64>) -> Tier {
        match score {
            // A show not judged yet is given the middle ground.
            None => Tier::Occasional,
            Some(score) if score >= REGULAR_SCORE => Tier::Regular,
            Some(score) if score >= OCCASIONAL_SCORE => Tier::Occasional,
            Some(_) => Tier::Dormant,
        }
    }

    fn lower(self) -> Tier {
        match self {
            Tier::Regular => Tier::Occasional,
            Tier::Occasional | Tier::Dormant => Tier::Dormant,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Tier::Regular => "regular",
            Tier::Occasional => "occasional",
            Tier::Dormant => "dormant",
        }
    }
}

/// What the rotation decided.
#[derive(Debug, Clone, PartialEq)]
pub struct Rotation {
    /// What to remember; its `episodes` are the ones to put in the drive.
    pub state: RotationState,
    /// One line per show: how it stands and why it is in or out today.
    pub report: Vec<String>,
}

/// How much of an episode the user got through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heard {
    Fully,
    Sampled,
    Untouched,
}

fn heard(episode: &Episode) -> Heard {
    // Spotify's `fully_played` flag is not always right when episodes are
    // read a page at a time, so the position counts as well.
    let near_end = episode.duration_ms > 0
        && episode.resume_position_ms as f64 >= episode.duration_ms as f64 * HEARD_SHARE;
    if episode.finished || near_end {
        Heard::Fully
    } else if episode.resume_position_ms >= SAMPLED_MS {
        Heard::Sampled
    } else {
        Heard::Untouched
    }
}

/// How much of a show's recent episodes was heard, from 0 to 1. Episodes
/// out less than a day are left out: nobody has had time to hear them yet.
/// `None` when there is nothing old enough to judge by.
fn observed_score(episodes: &[Episode], today: i64) -> Option<f64> {
    let judged: Vec<f64> = episodes
        .iter()
        .filter(|episode| episode.released_day.is_none_or(|day| day < today))
        .map(|episode| match heard(episode) {
            Heard::Fully => 1.0,
            Heard::Sampled => SAMPLED_WORTH,
            Heard::Untouched => 0.0,
        })
        .collect();
    if judged.is_empty() {
        return None;
    }
    Some(judged.iter().sum::<f64>() / judged.len() as f64)
}

/// How many days an episode stays worth offering. A daily show's episode is
/// stale after two days; a weekly one's lasts two weeks. Twice the usual gap
/// between episodes, kept between 2 and 14 days.
fn fresh_days(episodes: &[Episode]) -> i64 {
    let mut days: Vec<i64> = episodes.iter().filter_map(|e| e.released_day).collect();
    days.sort_unstable();
    let mut gaps: Vec<i64> = days.windows(2).map(|pair| pair[1] - pair[0]).collect();
    if gaps.is_empty() {
        return 7;
    }
    gaps.sort_unstable();
    let median = gaps[gaps.len() / 2];
    (median * 2).clamp(2, 14)
}

/// The newest episode worth offering: not heard to the end, and still fresh.
fn next_episode(episodes: &[Episode], today: i64) -> Option<Episode> {
    let fresh = fresh_days(episodes);
    episodes
        .iter()
        .filter(|episode| heard(episode) != Heard::Fully)
        .find(|episode| episode.released_day.is_some_and(|day| today - day <= fresh))
        .cloned()
}

fn minutes(ms: u64) -> u64 {
    (ms + 30_000) / 60_000
}

/// A show looked at today.
struct Looked {
    show: Show,
    tier: Tier,
    memory: ShowMemory,
    episode: Option<Episode>,
    /// Whether the episode the last drive offered from this show was played:
    /// `None` when nothing was offered or it can no longer be checked.
    offer_played: Option<bool>,
    /// Why the show is not in today's drive, before the budget is applied.
    left_out: Option<String>,
}

/// Decides which followed podcasts go into today's drive.
///
/// `listed` are the IDs of the shows the settings list one by one; they are
/// in the drive anyway, so the rotation leaves them alone. `today` is the
/// day, counted from 1970.
pub fn rotate(
    source: &mut impl Source,
    settings: &RotationConfig,
    listed: &[String],
    previous: Option<&RotationState>,
    today: i64,
    market: Option<&str>,
) -> Result<Rotation> {
    if !source.knows_finished_episodes() {
        return Err(Error::RotationNeedsLogin);
    }
    let previous = previous.cloned().unwrap_or_default();
    let mut excluded: HashSet<String> = listed.iter().cloned().collect();
    for show in &settings.exclude {
        excluded.insert(spotify_id(show, "show")?);
    }

    let followed = source.followed_shows()?;
    let followed_ids: HashSet<String> = followed.iter().map(|show| show.id.clone()).collect();
    let mut shows: Vec<Show> = followed
        .into_iter()
        .filter(|show| !excluded.contains(&show.id))
        .collect();
    // Discovered shows the user took to stay in the rotation, until they
    // follow them, when they come in as followed shows anyway.
    for (id, memory) in &previous.shows {
        if memory.discovered && !memory.dropped && !followed_ids.contains(id) {
            shows.push(Show {
                id: id.clone(),
                name: memory.name.clone(),
                ..Show::default()
            });
        }
    }

    // Look at every show and update what is known about it.
    let mut looked = Vec::new();
    for show in shows {
        let recent = source.show_episodes(&show, RECENT_EPISODES, 0, market)?;
        let mut memory = previous.shows.get(&show.id).cloned().unwrap_or_default();
        if followed_ids.contains(&show.id) {
            memory.discovered = false;
        }
        looked.push(look_at(show, memory, &recent, today));
    }

    // Count skips only if the last drive was listened to at all. A day off
    // should not count against every show in it.
    let drive_was_used = looked.iter().any(|show| show.offer_played == Some(true));
    let mut report = Vec::new();
    if !drive_was_used && looked.iter().any(|show| show.offer_played == Some(false)) {
        report.push(
            "None of the episodes in the last drive were played, so this run does not count \
             them as skipped."
                .to_string(),
        );
    }
    for show in &mut looked {
        match show.offer_played {
            Some(true) => show.memory.ignored_offers = 0,
            Some(false) if drive_was_used => {
                show.memory.ignored_offers = show.memory.ignored_offers.saturating_add(1);
            }
            _ => {}
        }
        show.memory.offered = None;
        settle_tier(show, settings, today);
    }

    let budget_ms = u64::from(settings.minutes) * 60_000;
    let mut used_ms = 0;
    let mut chosen: Vec<Episode> = Vec::new();

    // Regulars first, best liked first; then occasionals, longest waiting
    // first; then at most one dormant show, the one longest left alone.
    let mut order: Vec<usize> = (0..looked.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&looked[a], &looked[b]);
        a.tier.cmp(&b.tier).then_with(|| match a.tier {
            Tier::Regular => b
                .memory
                .score
                .unwrap_or(0.0)
                .total_cmp(&a.memory.score.unwrap_or(0.0)),
            _ => a.memory.last_included_day.cmp(&b.memory.last_included_day),
        })
    });
    let mut dormant_taken = false;
    for index in order {
        let show = &mut looked[index];
        if show.left_out.is_some() {
            continue;
        }
        let Some(episode) = show.episode.clone() else {
            continue;
        };
        if show.tier == Tier::Dormant && dormant_taken {
            show.left_out = Some("another dormant show had today's retry".to_string());
            continue;
        }
        let length = length_ms(&episode);
        if used_ms + length > budget_ms {
            show.left_out = Some(format!(
                "no room left in the {}-minute budget",
                settings.minutes
            ));
            continue;
        }
        used_ms += length;
        dormant_taken |= show.tier == Tier::Dormant;
        show.memory.last_included_day = Some(today);
        show.memory.offered = Some(episode.uri.clone());
        chosen.push(episode);
    }

    let mut memories = previous.shows.clone();
    for show in &looked {
        report.push(describe(show));
        memories.insert(show.show.id.clone(), show.memory.clone());
    }

    let mut discovered_days: Vec<i64> = previous
        .discovered_days
        .iter()
        .copied()
        .filter(|day| today - day < 7)
        .collect();
    if discovery_due(settings, &discovered_days, today) && used_ms < budget_ms {
        let favourites: Vec<&Show> = looked
            .iter()
            .filter(|show| show.tier == Tier::Regular && !show.memory.discovered)
            .map(|show| &show.show)
            .collect();
        let all: Vec<&Show> = looked.iter().map(|show| &show.show).collect();
        let languages = languages_of(if favourites.is_empty() {
            &all
        } else {
            &favourites
        });
        let known: HashSet<String> = excluded
            .iter()
            .chain(&followed_ids)
            .chain(memories.keys())
            .cloned()
            .collect();
        let room_ms = budget_ms - used_ms;
        let limit_ms = u64::from(settings.long_episode_minutes) * 60_000;
        let found = discover(
            source,
            &favourites,
            &settings.topics,
            &languages,
            &known,
            room_ms.min(limit_ms),
            market,
        )?;
        match found {
            Some((show, episode)) => {
                report.push(format!(
                    "{}: new to you (by {}), trying \"{}\" ({} min).",
                    show.name,
                    if show.publisher.is_empty() {
                        "unknown"
                    } else {
                        &show.publisher
                    },
                    episode.name,
                    minutes(episode.duration_ms)
                ));
                memories.insert(
                    show.id.clone(),
                    ShowMemory {
                        name: show.name.clone(),
                        last_included_day: Some(today),
                        offered: Some(episode.uri.clone()),
                        discovered: true,
                        ..ShowMemory::default()
                    },
                );
                discovered_days.push(today);
                chosen.push(episode);
            }
            None => report.push("No new podcast worth trying was found today.".to_string()),
        }
    }

    Ok(Rotation {
        state: RotationState {
            episodes: chosen,
            shows: memories,
            discovered_days,
        },
        report,
    })
}

/// Updates what is known about a show from its recent episodes.
fn look_at(show: Show, mut memory: ShowMemory, recent: &[Episode], today: i64) -> Looked {
    memory.name = show.name.clone();

    // Did the user get to the episode the last drive offered? When it is
    // no longer among the newest, there is nothing to learn from it.
    let offer_played = memory.offered.as_ref().and_then(|offered| {
        recent
            .iter()
            .find(|episode| &episode.uri == offered)
            .map(|episode| heard(episode) != Heard::Untouched)
    });

    // A discovered show is judged only by the episodes the drive offered:
    // the user cannot be blamed for not hearing it before they knew it.
    let observed = if memory.discovered {
        offer_played.map(|played| if played { 1.0 } else { 0.0 })
    } else {
        observed_score(recent, today)
    };
    if let Some(observed) = observed {
        memory.score = Some(match memory.score {
            Some(old) => old * (1.0 - NEW_LOOK_WEIGHT) + observed * NEW_LOOK_WEIGHT,
            None => observed,
        });
    }

    Looked {
        tier: Tier::from_score(memory.score),
        episode: next_episode(recent, today),
        offer_played,
        show,
        memory,
        left_out: None,
    }
}

/// Applies the rules that keep a show out today: skipped offers, rest days,
/// and episodes too long for how much the user cares about the show.
fn settle_tier(show: &mut Looked, settings: &RotationConfig, today: i64) {
    if show.memory.ignored_offers >= IGNORED_LIMIT {
        if show.memory.discovered {
            show.memory.dropped = true;
            show.left_out = Some("its episodes were skipped; it will not be tried again".into());
            return;
        }
        show.tier = show.tier.lower();
    }
    let since = show.memory.last_included_day.map(|day| today - day);
    let Some(episode) = &show.episode else {
        show.left_out = Some("nothing new and unheard".to_string());
        return;
    };
    match (show.tier, since) {
        (Tier::Occasional, Some(days)) if days < OCCASIONAL_REST_DAYS => {
            show.left_out = Some(format!("resting, it was in the drive {days} day(s) ago"));
        }
        (Tier::Dormant, Some(days)) if days < DORMANT_RETRY_DAYS => {
            show.left_out = Some(format!(
                "not tried again until {DORMANT_RETRY_DAYS} days pass"
            ));
        }
        _ => {}
    }
    let limit_ms = u64::from(settings.long_episode_minutes) * 60_000;
    if show.left_out.is_none() && show.tier != Tier::Regular && length_ms(episode) > limit_ms {
        show.left_out = Some(format!(
            "\"{}\" is {} min, long for a show you do not listen to often",
            episode.name,
            minutes(episode.duration_ms)
        ));
    }
}

fn length_ms(episode: &Episode) -> u64 {
    if episode.duration_ms == 0 {
        UNKNOWN_LENGTH_MS
    } else {
        episode.duration_ms
    }
}

/// One line for the run's report.
fn describe(show: &Looked) -> String {
    let standing = match show.memory.score {
        Some(score) => format!("{}, {:.0}% heard", show.tier.as_str(), score * 100.0),
        None => format!("{}, not judged yet", show.tier.as_str()),
    };
    let outcome = match (&show.left_out, &show.episode) {
        (Some(reason), _) => format!("left out: {reason}"),
        (None, Some(episode)) if show.memory.offered.is_some() => format!(
            "added \"{}\" ({} min)",
            episode.name,
            minutes(episode.duration_ms)
        ),
        _ => "left out".to_string(),
    };
    let tip = if show.memory.discovered && show.tier != Tier::Dormant && show.memory.score.is_some()
    {
        " You seem to like it: follow it on Spotify to keep it."
    } else {
        ""
    };
    format!("{} ({standing}): {outcome}.{tip}", show.show.name)
}

/// Whether today is a day to try a podcast the user does not follow: fewer
/// than `discover_per_week` were tried in the last seven days, spread out
/// over the week.
fn discovery_due(settings: &RotationConfig, recent_days: &[i64], today: i64) -> bool {
    let per_week = settings.discover_per_week;
    if per_week == 0 || recent_days.len() >= per_week as usize {
        return false;
    }
    let spacing = i64::from(7 / per_week).max(1);
    recent_days.iter().all(|day| today - day >= spacing)
}

/// The main language tags (`it` from `it-IT`) of some shows.
fn languages_of(shows: &[&Show]) -> HashSet<String> {
    shows
        .iter()
        .flat_map(|show| &show.languages)
        .map(|tag| main_language(tag))
        .collect()
}

fn main_language(tag: &str) -> String {
    tag.split('-').next().unwrap_or(tag).to_ascii_lowercase()
}

/// Looks for one podcast the user does not follow and that is likely to
/// suit them: first other shows by the publishers of their favourites, then
/// shows on the topics they listed. Only shows in a language of their
/// favourites count. Returns the show and its newest episode, if one fits
/// in `max_ms`.
///
/// Spotify has no way to ask for similar podcasts, so this is a search and
/// no more than an educated guess.
fn discover(
    source: &mut impl Source,
    favourites: &[&Show],
    topics: &[String],
    languages: &HashSet<String>,
    known: &HashSet<String>,
    max_ms: u64,
    market: Option<&str>,
) -> Result<Option<(Show, Episode)>> {
    let mut candidates: Vec<Show> = Vec::new();
    let mut publishers: Vec<&str> = Vec::new();
    for show in favourites {
        let publisher = show.publisher.trim();
        if !publisher.is_empty() && !publishers.contains(&publisher) {
            publishers.push(publisher);
        }
    }
    for publisher in publishers.into_iter().take(PUBLISHERS_SEARCHED) {
        let found = source.search_shows(publisher, SEARCH_LIMIT_MAX, market)?;
        candidates.extend(
            found
                .into_iter()
                .filter(|show| show.publisher.trim().eq_ignore_ascii_case(publisher)),
        );
    }
    for topic in topics {
        candidates.extend(source.search_shows(topic.trim(), SEARCH_LIMIT_MAX, market)?);
    }

    let mut seen = HashSet::new();
    let suitable = candidates.into_iter().filter(|show| {
        let speaks = languages.is_empty()
            || show
                .languages
                .iter()
                .any(|tag| languages.contains(&main_language(tag)));
        speaks && !known.contains(&show.id) && seen.insert(show.id.clone())
    });
    for show in suitable.take(DISCOVERY_LOOKUPS) {
        let newest = source.show_episodes(&show, 1, 0, market)?;
        let Some(episode) = newest.into_iter().next() else {
            continue;
        };
        if episode.duration_ms > 0 && episode.duration_ms <= max_ms {
            return Ok(Some((show, episode)));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scaletta_core::{Track, days_from_civil};

    const MINUTE: u64 = 60_000;

    fn today() -> i64 {
        days_from_civil(2026, 12, 10)
    }

    /// Stands in for Spotify with a fixed set of shows and search answers.
    #[derive(Default)]
    struct Fake {
        followed: Vec<(Show, Vec<Episode>)>,
        /// Shows that turn up only in searches, with their episodes.
        others: Vec<(Show, Vec<Episode>)>,
        searches: BTreeMap<String, Vec<String>>,
        calls: Vec<String>,
        no_login: bool,
    }

    impl Fake {
        fn all(&self) -> impl Iterator<Item = &(Show, Vec<Episode>)> {
            self.followed.iter().chain(&self.others)
        }
    }

    impl Source for Fake {
        fn show(&mut self, _: &str, _: Option<&str>) -> scaletta_core::Result<Show> {
            unreachable!("the rotation never looks a show up by itself")
        }

        fn show_episodes(
            &mut self,
            show: &Show,
            limit: u8,
            offset: usize,
            _: Option<&str>,
        ) -> scaletta_core::Result<Vec<Episode>> {
            self.calls.push(format!("episodes {} {limit}", show.id));
            let episodes = self
                .all()
                .find(|(known, _)| known.id == show.id)
                .map(|(_, episodes)| episodes.clone())
                .unwrap_or_default();
            Ok(episodes
                .into_iter()
                .skip(offset)
                .take(usize::from(limit))
                .collect())
        }

        fn knows_finished_episodes(&self) -> bool {
            !self.no_login
        }

        fn followed_shows(&mut self) -> scaletta_core::Result<Vec<Show>> {
            self.calls.push("followed".to_string());
            Ok(self.followed.iter().map(|(show, _)| show.clone()).collect())
        }

        fn search_shows(
            &mut self,
            query: &str,
            _: u8,
            _: Option<&str>,
        ) -> scaletta_core::Result<Vec<Show>> {
            self.calls.push(format!("search {query}"));
            let ids = self.searches.get(query).cloned().unwrap_or_default();
            Ok(ids
                .iter()
                .filter_map(|id| self.all().find(|(show, _)| &show.id == id))
                .map(|(show, _)| show.clone())
                .collect())
        }

        fn top_tracks(
            &mut self,
            _: scaletta_core::TimeRange,
            _: usize,
        ) -> scaletta_core::Result<Vec<Track>> {
            unreachable!()
        }

        fn search_tracks(
            &mut self,
            _: &str,
            _: u8,
            _: Option<&str>,
        ) -> scaletta_core::Result<Vec<Track>> {
            unreachable!()
        }

        fn playlist_tracks(&mut self, _: &str) -> scaletta_core::Result<Vec<Track>> {
            unreachable!()
        }
    }

    fn show(id: &str, publisher: &str, language: &str) -> Show {
        Show {
            id: id.to_string(),
            name: format!("Show {id}"),
            publisher: publisher.to_string(),
            languages: vec![language.to_string()],
        }
    }

    /// Ten episodes, newest first, one every `gap` days, the newest out
    /// today. The first `heard` (counting from the second newest) were
    /// listened to the end, and every episode is `minutes` long.
    fn episodes(id: &str, gap: i64, heard: usize, minutes: u64) -> Vec<Episode> {
        (0..10)
            .map(|n| Episode {
                uri: format!("{id}/e{n}"),
                name: format!("{id} episode {n}"),
                show: format!("Show {id}"),
                finished: n >= 1 && n <= heard,
                duration_ms: minutes * MINUTE,
                released_day: Some(today() - gap * i64::try_from(n).unwrap()),
                resume_position_ms: 0,
            })
            .collect()
    }

    fn settings() -> RotationConfig {
        RotationConfig {
            discover_per_week: 0,
            ..RotationConfig::default()
        }
    }

    fn run(
        fake: &mut Fake,
        settings: &RotationConfig,
        previous: Option<&RotationState>,
    ) -> Rotation {
        rotate(fake, settings, &[], previous, today(), None).unwrap()
    }

    fn chosen(rotation: &Rotation) -> Vec<&str> {
        rotation
            .state
            .episodes
            .iter()
            .map(|e| e.uri.as_str())
            .collect()
    }

    fn remembered(previous: &[(&str, ShowMemory)]) -> RotationState {
        RotationState {
            shows: previous
                .iter()
                .map(|(id, memory)| (id.to_string(), memory.clone()))
                .collect(),
            ..RotationState::default()
        }
    }

    #[test]
    fn scores_shows_by_how_much_of_them_was_heard() {
        let mut fake = Fake {
            followed: vec![
                (show("news", "", "it"), episodes("news", 1, 9, 15)),
                (show("talk", "", "it"), episodes("talk", 7, 2, 15)),
                (show("never", "", "it"), episodes("never", 3, 0, 15)),
            ],
            ..Fake::default()
        };
        let rotation = run(&mut fake, &settings(), None);

        let score = |id: &str| rotation.state.shows[id].score.unwrap();
        // The newest episode, out today, is not judged: 9 of 9 heard.
        assert_eq!(score("news"), 1.0);
        assert!((score("talk") - 2.0 / 9.0).abs() < 1e-9);
        assert_eq!(score("never"), 0.0);
        // A regular, an occasional and a dormant show, in that order.
        assert_eq!(chosen(&rotation), ["news/e0", "talk/e0", "never/e0"]);
    }

    #[test]
    fn a_sampled_episode_counts_for_less_than_one_heard() {
        let mut list = episodes("talk", 1, 0, 30);
        list[1].resume_position_ms = 10 * MINUTE; // sampled
        list[2].resume_position_ms = 25 * MINUTE; // past 80%: heard
        let mut fake = Fake {
            followed: vec![(show("talk", "", "it"), list)],
            ..Fake::default()
        };
        let rotation = run(&mut fake, &settings(), None);
        let score = rotation.state.shows["talk"].score.unwrap();
        assert!((score - 1.4 / 9.0).abs() < 1e-9, "{score}");
    }

    #[test]
    fn a_score_moves_gradually() {
        let mut fake = Fake {
            followed: vec![(show("talk", "", "it"), episodes("talk", 1, 0, 15))],
            ..Fake::default()
        };
        let previous = remembered(&[(
            "talk",
            ShowMemory {
                score: Some(1.0),
                ..ShowMemory::default()
            },
        )]);
        let rotation = run(&mut fake, &settings(), Some(&previous));
        assert!((rotation.state.shows["talk"].score.unwrap() - 0.6).abs() < 1e-9);
    }

    #[test]
    fn occasionals_rest_and_dormant_shows_wait_weeks_for_a_retry() {
        let mut fake = Fake {
            followed: vec![
                (show("news", "", "it"), episodes("news", 1, 9, 15)),
                (show("talk", "", "it"), episodes("talk", 1, 2, 15)),
                (show("never", "", "it"), episodes("never", 1, 0, 15)),
            ],
            ..Fake::default()
        };
        let lately = |days_ago: i64, score: f64| ShowMemory {
            score: Some(score),
            last_included_day: Some(today() - days_ago),
            ..ShowMemory::default()
        };

        let recent = remembered(&[
            ("news", lately(1, 1.0)),
            ("talk", lately(1, 0.2)),
            ("never", lately(5, 0.0)),
        ]);
        let rotation = run(&mut fake, &settings(), Some(&recent));
        assert_eq!(chosen(&rotation), ["news/e0"]);
        assert!(rotation.report.iter().any(|line| line.contains("resting")));

        let long_ago = remembered(&[
            ("news", lately(1, 1.0)),
            ("talk", lately(3, 0.2)),
            ("never", lately(30, 0.0)),
        ]);
        let rotation = run(&mut fake, &settings(), Some(&long_ago));
        assert_eq!(chosen(&rotation), ["news/e0", "talk/e0", "never/e0"]);
        assert_eq!(
            rotation.state.shows["talk"].last_included_day,
            Some(today())
        );
    }

    #[test]
    fn only_one_dormant_show_is_retried_per_drive() {
        let mut fake = Fake {
            followed: vec![
                (show("a", "", "it"), episodes("a", 1, 0, 10)),
                (show("b", "", "it"), episodes("b", 1, 0, 10)),
            ],
            ..Fake::default()
        };
        let rotation = run(&mut fake, &settings(), None);
        assert_eq!(chosen(&rotation), ["a/e0"]);
    }

    #[test]
    fn the_time_budget_limits_the_podcasts() {
        let mut fake = Fake {
            followed: ["a", "b", "c"]
                .iter()
                .map(|id| (show(id, "", "it"), episodes(id, 1, 9, 25)))
                .collect(),
            ..Fake::default()
        };
        let rotation = run(&mut fake, &settings(), None);
        assert_eq!(chosen(&rotation), ["a/e0", "b/e0"]);
        assert!(
            rotation
                .report
                .iter()
                .any(|line| line.contains("60-minute budget"))
        );
    }

    #[test]
    fn long_episodes_come_only_from_regulars() {
        let mut fake = Fake {
            followed: vec![
                (show("fan", "", "it"), episodes("fan", 7, 9, 50)),
                (show("meh", "", "it"), episodes("meh", 7, 2, 50)),
            ],
            ..Fake::default()
        };
        let settings = RotationConfig {
            minutes: 120,
            ..settings()
        };
        let rotation = run(&mut fake, &settings, None);
        assert_eq!(chosen(&rotation), ["fan/e0"]);
        assert!(
            rotation
                .report
                .iter()
                .any(|line| line.contains("50 min, long"))
        );
    }

    #[test]
    fn stale_news_is_not_offered_but_an_unheard_older_weekly_is() {
        // A daily show whose newest episode is three days old.
        let mut daily = episodes("daily", 1, 0, 10);
        daily.drain(..3);
        // A weekly show whose newest episode was heard; the one before, a
        // week old, was not.
        let mut weekly = episodes("weekly", 7, 0, 10);
        weekly[0].finished = true;
        let mut fake = Fake {
            followed: vec![
                (show("daily", "", "it"), daily),
                (show("weekly", "", "it"), weekly),
            ],
            ..Fake::default()
        };
        let rotation = run(&mut fake, &settings(), None);
        assert_eq!(chosen(&rotation), ["weekly/e1"]);
    }

    #[test]
    fn skipped_offers_count_only_when_the_drive_was_listened_to() {
        let mut news = episodes("news", 1, 9, 10);
        let talk = episodes("talk", 1, 9, 10);
        news[1].resume_position_ms = 9 * MINUTE; // yesterday's offer, heard
        let mut fake = Fake {
            followed: vec![
                (show("news", "", "it"), news),
                (show("talk", "", "it"), talk),
            ],
            ..Fake::default()
        };
        let offered = |uri: &str| ShowMemory {
            score: Some(1.0),
            offered: Some(uri.to_string()),
            ..ShowMemory::default()
        };
        // The user heard yesterday's news but not the talk show's episode,
        // which (in this made-up history) was left untouched.
        fake.followed[1].1[1].finished = false;
        let previous = remembered(&[("news", offered("news/e1")), ("talk", offered("talk/e1"))]);
        let rotation = run(&mut fake, &settings(), Some(&previous));
        assert_eq!(rotation.state.shows["news"].ignored_offers, 0);
        assert_eq!(rotation.state.shows["talk"].ignored_offers, 1);

        // Nothing at all was played: a day off, not a verdict.
        fake.followed[0].1[1].resume_position_ms = 0;
        fake.followed[0].1[1].finished = false;
        let rotation = run(&mut fake, &settings(), Some(&previous));
        assert_eq!(rotation.state.shows["talk"].ignored_offers, 0);
        assert!(rotation.report[0].contains("does not count"));
    }

    #[test]
    fn a_show_skipped_twice_drops_a_tier() {
        let mut fake = Fake {
            followed: vec![(show("news", "", "it"), episodes("news", 1, 9, 10))],
            ..Fake::default()
        };
        let previous = remembered(&[(
            "news",
            ShowMemory {
                score: Some(1.0),
                ignored_offers: 2,
                last_included_day: Some(today() - 1),
                ..ShowMemory::default()
            },
        )]);
        let rotation = run(&mut fake, &settings(), Some(&previous));
        // Now an occasional, and occasionals rest after appearing.
        assert!(chosen(&rotation).is_empty());
    }

    #[test]
    fn listed_and_excluded_shows_are_left_to_the_settings() {
        let mut fake = Fake {
            followed: ["listed", "excluded", "free"]
                .iter()
                .map(|id| (show(id, "", "it"), episodes(id, 1, 9, 10)))
                .collect(),
            ..Fake::default()
        };
        let settings = RotationConfig {
            exclude: vec!["spotify:show:excluded".to_string()],
            ..settings()
        };
        let rotation = rotate(
            &mut fake,
            &settings,
            &["listed".to_string()],
            None,
            today(),
            None,
        )
        .unwrap();
        assert_eq!(chosen(&rotation), ["free/e0"]);
        assert!(!fake.calls.iter().any(|call| call.contains("listed")));
    }

    #[test]
    fn needs_a_login_that_says_what_was_heard() {
        let mut fake = Fake {
            no_login: true,
            ..Fake::default()
        };
        let error = rotate(&mut fake, &settings(), &[], None, today(), None).unwrap_err();
        assert!(matches!(error, Error::RotationNeedsLogin));
        assert!(fake.calls.is_empty());
    }

    /// A user whose favourite is by Will Media, with searches that find
    /// another Will Media show, one by someone else, and an English one.
    fn discovering() -> Fake {
        Fake {
            followed: vec![(
                show("essential", "Will Media", "it"),
                episodes("essential", 1, 9, 10),
            )],
            others: vec![
                (
                    show("cousin", "will media", "it-IT"),
                    episodes("cousin", 7, 0, 20),
                ),
                (
                    show("stranger", "Other", "it"),
                    episodes("stranger", 7, 0, 20),
                ),
                (show("english", "", "en"), episodes("english", 7, 0, 20)),
                (
                    show("topical", "Other", "it"),
                    episodes("topical", 7, 0, 20),
                ),
            ],
            searches: BTreeMap::from([
                (
                    "Will Media".to_string(),
                    vec!["essential".into(), "stranger".into(), "cousin".into()],
                ),
                (
                    "economia".to_string(),
                    vec!["english".into(), "topical".into()],
                ),
            ]),
            ..Fake::default()
        }
    }

    #[test]
    fn discovery_tries_a_show_by_the_publisher_of_a_favourite() {
        let mut fake = discovering();
        let settings = RotationConfig {
            topics: vec!["economia".to_string()],
            ..RotationConfig::default()
        };
        let rotation = run(&mut fake, &settings, None);

        assert_eq!(chosen(&rotation), ["essential/e0", "cousin/e0"]);
        let memory = &rotation.state.shows["cousin"];
        assert!(memory.discovered);
        assert_eq!(memory.offered.as_deref(), Some("cousin/e0"));
        assert_eq!(rotation.state.discovered_days, [today()]);
    }

    #[test]
    fn discovery_falls_back_on_topics_in_the_users_language() {
        let mut fake = discovering();
        fake.searches.remove("Will Media");
        let settings = RotationConfig {
            topics: vec!["economia".to_string()],
            ..RotationConfig::default()
        };
        let rotation = run(&mut fake, &settings, None);
        assert_eq!(chosen(&rotation), ["essential/e0", "topical/e0"]);
    }

    #[test]
    fn discovery_is_spread_over_the_week() {
        let mut fake = discovering();
        let previous = RotationState {
            discovered_days: vec![today() - 2],
            ..RotationState::default()
        };
        // Twice a week: at least three days apart.
        let rotation = run(&mut fake, &RotationConfig::default(), Some(&previous));
        assert_eq!(chosen(&rotation), ["essential/e0"]);
        assert!(!fake.calls.iter().any(|call| call.starts_with("search")));
    }

    #[test]
    fn a_discovered_show_is_kept_while_heard_and_dropped_when_skipped() {
        let mut fake = discovering();
        // Yesterday the drive offered the essential and the cousin; both were
        // heard.
        fake.followed[0].1[1].finished = true;
        fake.others[0].1[1].finished = true;
        let previous = remembered(&[
            (
                "essential",
                ShowMemory {
                    score: Some(1.0),
                    offered: Some("essential/e1".into()),
                    ..ShowMemory::default()
                },
            ),
            (
                "cousin",
                ShowMemory {
                    name: "Show cousin".into(),
                    discovered: true,
                    offered: Some("cousin/e1".into()),
                    ..ShowMemory::default()
                },
            ),
        ]);
        let settings = settings();
        let rotation = run(&mut fake, &settings, Some(&previous));
        let cousin = &rotation.state.shows["cousin"];
        assert_eq!(cousin.score, Some(1.0));
        assert!(!cousin.dropped);
        assert!(
            rotation
                .report
                .iter()
                .any(|line| line.contains("follow it"))
        );

        // Had it been skipped twice, it would be dropped for good.
        fake.others[0].1[1].finished = false;
        let mut skipped = previous.clone();
        skipped.shows.get_mut("cousin").unwrap().ignored_offers = 1;
        let rotation = run(&mut fake, &settings, Some(&skipped));
        assert!(rotation.state.shows["cousin"].dropped);
        assert_eq!(chosen(&rotation), ["essential/e0"]);
    }

    #[test]
    fn freshness_follows_how_often_a_show_comes_out() {
        assert_eq!(fresh_days(&episodes("d", 1, 0, 1)), 2);
        assert_eq!(fresh_days(&episodes("w", 7, 0, 1)), 14);
        assert_eq!(fresh_days(&episodes("x", 3, 0, 1)), 6);
        assert_eq!(fresh_days(&[]), 7);
    }
}
