//! The podcast rotation: which of the podcasts the user follows go into
//! today's drive.
//!
//! Spotify does not say when someone listened to an episode, only how far
//! they got. So the rotation looks at each show's recent episodes and scores
//! the show by how much of them was heard. Once a week the shows are ranked
//! by that score and put in tiers A, B, C... Tier A holds about as many
//! shows as episodes the user gets through in a drive; each tier after it
//! is half as big again and plays half as often (every 1, 2, 4, 8 days...),
//! until every show has a tier. So a heavy listener has bigger tiers, and
//! each show plays more often. A show plays when its tier is due and it has
//! a fresh episode the user has not heard. Fixed tiers can be set instead.
//!
//! The episodes put in the drive teach it too: an offered episode left
//! untouched counts against its show, and two in a row move it down a tier
//! until the next ranking. Podcasts the user does not follow can
//! be tried a couple of times a week ("discovery"); see [`discover`].
//!
//! Everything is limited by a time budget, so the drive does not turn into
//! an afternoon of talk.

use std::collections::{BTreeMap, HashSet};

use scaletta_core::{Episode, SCOPE_LIBRARY, SEARCH_LIMIT_MAX, Show, spotify_id};
use serde::{Deserialize, Serialize};

use crate::config::RotationConfig;
use crate::error::{Error, Result};
use crate::plan::missing_permission;
use crate::source::{Source, newest_episodes};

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
/// Days between two rankings into tiers.
const RANKING_DAYS: i64 = 7;
/// After this many offered episodes in a row were left untouched, a show
/// drops a tier, and a discovered show is dropped altogether.
const IGNORED_LIMIT: u8 = 2;
/// How many publishers of favourite shows are searched for more shows.
const PUBLISHERS_SEARCHED: usize = 3;
/// How many discovered shows are looked at before giving up for the day.
const DISCOVERY_LOOKUPS: usize = 3;
/// How many episodes of one show are read one by one, to make sure they
/// were not heard, before the show sits the day out.
const CONFIRM_TRIES: usize = 3;
/// How many episodes found heard that way each show remembers.
const HEARD_KEPT: usize = 10;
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
    /// The day the shows were last ranked into tiers.
    #[serde(default)]
    pub ranked_day: Option<i64>,
    /// The IDs of the shows the user followed at the last full run. Used in
    /// place of asking Spotify when the login cannot read them.
    #[serde(default)]
    pub followed: Vec<String>,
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
    /// The tier of the last ranking: 0 for A, 1 for B, and so on. Absent for
    /// a show that was not around then.
    #[serde(default)]
    pub tier: Option<u8>,
    /// Episodes that looked unheard in the show's episode list but were
    /// heard when read one by one, newest last. The list keeps saying
    /// otherwise, so they are remembered and not offered again.
    #[serde(default)]
    pub heard: Vec<String>,
}

/// A tier: 0 is A, the most listened to.
pub type Tier = u8;

/// Episodes a drive is taken to hold before anything is known.
const DEFAULT_CAPACITY: f64 = 3.0;
/// How much bigger each tier is than the one before.
const TIER_GROWTH: f64 = 1.5;
/// The most tiers there can be: A to Y, and Z for the rest.
const MAX_TIERS: usize = 25;

/// The tiers in use: how many shows go in each, and how often each plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// Sizes of the tiers from A on. The shows past them all make one more
    /// tier.
    pub sizes: Vec<usize>,
    /// How often each tier plays, in days: one more than `sizes`.
    pub every_days: Vec<i64>,
}

impl Layout {
    /// The tiers for `shows` shows. Fixed ones when the settings give them;
    /// otherwise tier A holds about `capacity` shows (the episodes the user
    /// gets through in a drive), each next tier is half as big again and
    /// plays half as often, until every show has a tier.
    pub fn new(settings: &RotationConfig, capacity: Option<f64>, shows: usize) -> Layout {
        if let (Some(sizes), Some(every_days)) = (&settings.tiers, &settings.every_days) {
            return Layout {
                sizes: sizes.clone(),
                every_days: every_days.clone(),
            };
        }
        let first = capacity
            .unwrap_or(DEFAULT_CAPACITY)
            .round()
            .clamp(1.0, 100.0);
        let mut sizes = Vec::new();
        let mut every_days = Vec::new();
        let mut placed = 0;
        let mut size = first;
        let mut every: i64 = 1;
        loop {
            // `size` is between 1 and a few thousand, so the cast is exact.
            let whole = size.round() as usize;
            every_days.push(every);
            if placed + whole >= shows || sizes.len() + 1 == MAX_TIERS {
                return Layout { sizes, every_days };
            }
            sizes.push(whole);
            placed += whole;
            size *= TIER_GROWTH;
            every = (every * 2).min(64);
        }
    }

    /// The tier of the shows past all the sized ones.
    pub fn last_tier(&self) -> Tier {
        Tier::try_from(self.sizes.len()).unwrap_or(Tier::MAX)
    }

    /// How often a tier plays, in days.
    pub fn every_days_for(&self, tier: Tier) -> i64 {
        let index = usize::from(tier).min(self.every_days.len().saturating_sub(1));
        self.every_days.get(index).copied().unwrap_or(1)
    }

    /// The tiers in words, for the run's report.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        for (tier, every) in self.every_days.iter().enumerate() {
            let letter = tier_letter(Tier::try_from(tier).unwrap_or(Tier::MAX));
            let size = match self.sizes.get(tier) {
                Some(size) => format!("{size} shows"),
                None => "the rest".to_string(),
            };
            let pace = if *every == 1 {
                "every day".to_string()
            } else {
                format!("every {every} days")
            };
            parts.push(format!("{letter}: {size}, {pace}"));
        }
        parts.join("; ")
    }
}

/// The letter of a tier: `A` for 0.
pub fn tier_letter(tier: Tier) -> char {
    char::from(b'A' + tier.min(25))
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
pub(crate) enum Heard {
    Fully,
    Sampled,
    Untouched,
}

pub(crate) fn heard(episode: &Episode) -> Heard {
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
/// `known_heard` are URIs already found heard another way.
fn next_episode(episodes: &[Episode], today: i64, known_heard: &[String]) -> Option<Episode> {
    let fresh = fresh_days(episodes);
    episodes
        .iter()
        .filter(|episode| heard(episode) != Heard::Fully)
        .filter(|episode| !known_heard.contains(&episode.uri))
        .find(|episode| episode.released_day.is_some_and(|day| today - day <= fresh))
        .cloned()
}

fn minutes(ms: u64) -> u64 {
    (ms + 30_000) / 60_000
}

/// A show looked at today.
struct Looked {
    show: Show,
    /// The tier the show plays in today: its ranked tier, one lower after
    /// skipped offers.
    tier: Tier,
    memory: ShowMemory,
    episode: Option<Episode>,
    /// The show's newest episodes, as its episode list gave them.
    recent: Vec<Episode>,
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
///
/// `capacity` is how many episodes the user gets through in a drive, when
/// known; the tiers are sized from it.
pub fn rotate(
    source: &mut impl Source,
    settings: &RotationConfig,
    listed: &[String],
    previous: Option<&RotationState>,
    today: i64,
    capacity: Option<f64>,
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

    // The followed shows need the library permission. A login from before
    // it was asked for still rotates the shows the rotation already knows,
    // so the drive keeps its podcasts until the user logs in again.
    let mut permission_note = None;
    let followed = if source.has_permission(SCOPE_LIBRARY) {
        source.followed_shows()?
    } else {
        permission_note = Some(missing_permission(
            SCOPE_LIBRARY,
            "newly followed podcasts are not seen; the rotation keeps to the shows it already knows",
        ));
        known_shows(&previous)
    };
    // In Spotify's order, which decides between equally ranked shows.
    let followed_order: Vec<String> = followed.iter().map(|show| show.id.clone()).collect();
    let followed_ids: HashSet<String> = followed_order.iter().cloned().collect();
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
    let mut report: Vec<String> = permission_note.into_iter().collect();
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
    }

    let layout = Layout::new(settings, capacity, looked.len());
    let last_tier = layout.last_tier();
    let ranked_day = match previous.ranked_day {
        Some(day) if today - day < RANKING_DAYS => day,
        _ => {
            rank(&mut looked, &layout.sizes);
            report.push(format!(
                "Tiers updated today from how much you heard ({}); the next update is in \
                 {RANKING_DAYS} days.",
                layout.describe()
            ));
            today
        }
    };
    for show in &mut looked {
        // A show followed since the last ranking waits in the last tier.
        show.tier = show.memory.tier.unwrap_or(last_tier).min(last_tier);
        settle_tier(show, settings, &layout, today);
    }

    let budget_ms = u64::from(settings.minutes) * 60_000;
    let mut used_ms = 0;
    let mut chosen: Vec<Episode> = Vec::new();

    // Tier A first, then B, and so on; within a tier, the show that has
    // waited longest first, then the better liked.
    let mut order: Vec<usize> = (0..looked.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&looked[a], &looked[b]);
        a.tier
            .cmp(&b.tier)
            .then_with(|| a.memory.last_included_day.cmp(&b.memory.last_included_day))
            .then_with(|| score_of(b).total_cmp(&score_of(a)))
    });
    for index in order {
        let show = &mut looked[index];
        if show.left_out.is_some() {
            continue;
        }
        let Some(episode) = confirmed_episode(source, show, today, market)? else {
            continue;
        };
        if let Some(reason) = too_long(show.tier, &episode, settings) {
            show.left_out = Some(reason);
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
            .filter(|show| show.tier == 0 && !show.memory.discovered)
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
            ranked_day: Some(ranked_day),
            followed: followed_order,
        },
        report,
    })
}

/// Updates what is known about a show from its recent episodes.
/// The shows the user followed at the last full run, as the rotation
/// remembers them, for when Spotify cannot be asked.
fn known_shows(previous: &RotationState) -> Vec<Show> {
    previous
        .followed
        .iter()
        .map(|id| Show {
            id: id.clone(),
            name: previous
                .shows
                .get(id)
                .map(|memory| memory.name.clone())
                .unwrap_or_default(),
            ..Show::default()
        })
        .collect()
}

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
        tier: memory.tier.unwrap_or(Tier::MAX),
        episode: next_episode(recent, today, &memory.heard),
        recent: recent.to_vec(),
        offer_played,
        show,
        memory,
        left_out: None,
    }
}

/// Ranks the shows by score into tiers of the given sizes; the shows past
/// them all go in one more tier at the end. A show not judged yet counts as
/// heard least.
fn rank(looked: &mut [Looked], sizes: &[usize]) {
    let mut order: Vec<usize> = (0..looked.len()).collect();
    order.sort_by(|&a, &b| {
        score_of(&looked[b])
            .total_cmp(&score_of(&looked[a]))
            .then_with(|| looked[a].show.name.cmp(&looked[b].show.name))
    });
    let mut tier: usize = 0;
    let mut room = sizes.first().copied().unwrap_or(0);
    for index in order {
        while tier < sizes.len() && room == 0 {
            tier += 1;
            room = sizes.get(tier).copied().unwrap_or(0);
        }
        looked[index].memory.tier = Some(u8::try_from(tier).unwrap_or(u8::MAX));
        room = room.saturating_sub(1);
    }
}

fn score_of(show: &Looked) -> f64 {
    show.memory.score.unwrap_or(-1.0)
}

/// Applies the rules that keep a show out today: skipped offers, its tier's
/// pace, and episodes too long for a show outside tier A.
fn settle_tier(show: &mut Looked, settings: &RotationConfig, layout: &Layout, today: i64) {
    if show.memory.ignored_offers >= IGNORED_LIMIT {
        if show.memory.discovered {
            show.memory.dropped = true;
            show.left_out = Some("its episodes were skipped; it will not be tried again".into());
            return;
        }
        show.tier = (show.tier + 1).min(layout.last_tier());
    }
    let Some(episode) = &show.episode else {
        show.left_out = Some("nothing new and unheard".to_string());
        return;
    };
    let every = layout.every_days_for(show.tier);
    if let Some(days) = show.memory.last_included_day.map(|day| today - day)
        && days < every
    {
        show.left_out = Some(format!("plays every {every} days, last {days} day(s) ago"));
        return;
    }
    show.left_out = too_long(show.tier, episode, settings);
}

/// Why `episode` is too long for a show in `tier`, if it is: long episodes
/// come only from tier A.
fn too_long(tier: Tier, episode: &Episode, settings: &RotationConfig) -> Option<String> {
    let limit_ms = u64::from(settings.long_episode_minutes) * 60_000;
    (tier != 0 && length_ms(episode) > limit_ms).then(|| {
        format!(
            "\"{}\" is {} min, long for a show outside tier A",
            episode.name,
            minutes(episode.duration_ms)
        )
    })
}

/// The show's episode for today, once Spotify confirms it was not heard.
///
/// A show's episode list does not always know what was heard: the app can
/// say "Finished" while the list says otherwise. Reading the episode by
/// itself gives the app's answer. An episode heard after all is remembered
/// and the next one is tried, a few times at most. `None`, with the reason
/// in `left_out`, when nothing unheard is left.
fn confirmed_episode(
    source: &mut impl Source,
    show: &mut Looked,
    today: i64,
    market: Option<&str>,
) -> Result<Option<Episode>> {
    for _ in 0..CONFIRM_TRIES {
        let Some(episode) = show.episode.clone() else {
            break;
        };
        let alone = source.episode(&episode.uri, market)?;
        if heard(&alone) != Heard::Fully {
            return Ok(Some(episode));
        }
        let known = &mut show.memory.heard;
        known.push(episode.uri.clone());
        let extra = known.len().saturating_sub(HEARD_KEPT);
        known.drain(..extra);
        show.episode = next_episode(&show.recent, today, &show.memory.heard);
    }
    show.episode = None;
    show.left_out = Some("its newest episodes are already heard".to_string());
    Ok(None)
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
    let tier = tier_letter(show.tier);
    let standing = match show.memory.score {
        Some(score) => format!("tier {tier}, {:.0}% heard", score * 100.0),
        None => format!("tier {tier}, not judged yet"),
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
    let tip = if show.memory.discovered && show.memory.score.is_some_and(|score| score >= 0.5) {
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
        let newest = newest_episodes(source, &show, 1, market)?;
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
        /// A login from before the library permission was asked for.
        no_library: bool,
        /// Episodes that look unheard in their show's list but are heard
        /// when read alone.
        heard_alone: Vec<String>,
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

        fn has_permission(&self, scope: &str) -> bool {
            !(self.no_library && scope == SCOPE_LIBRARY)
        }

        fn episode(&mut self, uri: &str, _: Option<&str>) -> scaletta_core::Result<Episode> {
            self.calls.push(format!("episode {uri}"));
            let alone = self
                .all()
                .flat_map(|(_, episodes)| episodes)
                .find(|episode| episode.uri == uri)
                .cloned()
                .unwrap_or_default();
            // Read alone, an episode says what the app says.
            let finished = alone.finished || self.heard_alone.iter().any(|heard| heard == uri);
            Ok(Episode { finished, ..alone })
        }

        fn recently_played(&mut self) -> scaletta_core::Result<Vec<scaletta_core::Play>> {
            unreachable!("the rotation does not read plays")
        }

        fn followed_shows(&mut self) -> scaletta_core::Result<Vec<Show>> {
            assert!(
                !self.no_library,
                "asked for followed shows without the permission"
            );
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
        rotate(fake, settings, &[], previous, today(), None, None).unwrap()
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
    fn remembers_the_followed_shows_and_uses_them_when_the_login_cannot_read_them() {
        let mut fake = Fake {
            followed: vec![
                (show("talk", "", "it"), episodes("talk", 1, 5, 15)),
                (show("news", "", "it"), episodes("news", 1, 5, 15)),
            ],
            ..Fake::default()
        };
        let first = run(&mut fake, &settings(), None);
        assert_eq!(first.state.followed, ["talk", "news"]);

        // Same shows, but now the login lacks the library permission.
        fake.no_library = true;
        fake.calls.clear();
        let second = rotate(
            &mut fake,
            &settings(),
            &[],
            Some(&first.state),
            today() + 1,
            None,
            None,
        )
        .unwrap();
        assert!(!fake.calls.contains(&"followed".to_string()));
        assert_eq!(second.state.followed, ["talk", "news"]);
        // The same choice as when Spotify is asked.
        fake.no_library = false;
        let asked = rotate(
            &mut fake,
            &settings(),
            &[],
            Some(&first.state),
            today() + 1,
            None,
            None,
        )
        .unwrap();
        assert!(!chosen(&asked).is_empty());
        assert_eq!(chosen(&second), chosen(&asked));
        assert_eq!(second.state.shows, asked.state.shows);
        assert!(
            second.report[0].contains("`user-library-read`")
                && second.report[0].contains("scaletta auth login"),
            "{:?}",
            second.report
        );
    }

    #[test]
    fn without_the_library_permission_or_a_past_run_the_rotation_is_empty_but_works() {
        let mut fake = Fake {
            followed: vec![(show("talk", "", "it"), episodes("talk", 1, 5, 15))],
            no_library: true,
            ..Fake::default()
        };
        let rotation = run(&mut fake, &settings(), None);
        assert!(chosen(&rotation).is_empty());
        assert!(
            rotation.report[0].contains("`user-library-read`"),
            "{:?}",
            rotation.report
        );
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
        // Ranked in that order, so they go in that order.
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
    fn an_episode_heard_in_the_app_is_not_offered_even_when_the_list_says_otherwise() {
        // A weekly show: the last three episodes are fresh. The list says
        // none was heard; read one by one, the two newest were.
        let mut fake = Fake {
            followed: vec![(show("talk", "", "it"), episodes("talk", 7, 0, 15))],
            heard_alone: vec!["talk/e0".to_string(), "talk/e1".to_string()],
            ..Fake::default()
        };
        let first = run(&mut fake, &settings(), None);
        assert_eq!(chosen(&first), ["talk/e2"]);
        assert_eq!(first.state.shows["talk"].heard, ["talk/e0", "talk/e1"]);

        // The next run remembers them and does not read them again.
        fake.calls.clear();
        let mut previous = first.state.clone();
        previous.shows.get_mut("talk").unwrap().last_included_day = None;
        let second = run(&mut fake, &settings(), Some(&previous));
        assert_eq!(chosen(&second), ["talk/e2"]);
        let read_alone: Vec<&String> = fake
            .calls
            .iter()
            .filter(|call| call.starts_with("episode "))
            .collect();
        assert_eq!(read_alone, ["episode talk/e2"]);

        // With every fresh episode heard, the show sits the day out.
        fake.heard_alone.push("talk/e2".to_string());
        let third = run(&mut fake, &settings(), Some(&previous));
        assert!(chosen(&third).is_empty());
        let report = third.report.join("\n");
        assert!(report.contains("already heard"), "{report}");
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

    /// Settings with small tiers: one show in A, two in B, the rest in C;
    /// A every day, B every 2 days, C every 4.
    fn small_tiers() -> RotationConfig {
        RotationConfig {
            tiers: Some(vec![1, 2]),
            every_days: Some(vec![1, 2, 4]),
            minutes: 600,
            ..settings()
        }
    }

    /// Five shows heard 9, 7, 5, 3 and 0 times out of 9.
    fn five_shows() -> Fake {
        Fake {
            followed: [("s9", 9), ("s7", 7), ("s5", 5), ("s3", 3), ("s0", 0)]
                .iter()
                .map(|(id, heard)| (show(id, "", "it"), episodes(id, 1, *heard, 10)))
                .collect(),
            ..Fake::default()
        }
    }

    fn tiers(rotation: &Rotation) -> Vec<(String, char)> {
        rotation
            .state
            .shows
            .iter()
            .map(|(id, memory)| (id.clone(), tier_letter(memory.tier.unwrap())))
            .collect()
    }

    #[test]
    fn ranks_shows_into_tiers_of_the_given_sizes() {
        let rotation = run(&mut five_shows(), &small_tiers(), None);

        let expected = [
            ("s0", 'C'),
            ("s3", 'C'),
            ("s5", 'B'),
            ("s7", 'B'),
            ("s9", 'A'),
        ];
        let expected: Vec<(String, char)> = expected
            .iter()
            .map(|(id, tier)| (id.to_string(), *tier))
            .collect();
        assert_eq!(tiers(&rotation), expected);
        assert_eq!(rotation.state.ranked_day, Some(today()));
        assert!(rotation.report[0].contains("Tiers updated today"));
        // Nothing has played yet, so every tier is due.
        assert_eq!(chosen(&rotation).len(), 5);
        assert_eq!(chosen(&rotation)[0], "s9/e0");
    }

    #[test]
    fn tiers_grow_with_how_much_the_user_listens() {
        let layout = |capacity: Option<f64>, shows: usize| {
            let layout = Layout::new(&settings(), capacity, shows);
            (layout.sizes, layout.every_days)
        };
        // A light listener: small tiers, and the last plays once a month.
        assert_eq!(
            layout(Some(2.0), 33),
            (vec![2, 3, 5, 7, 10], vec![1, 2, 4, 8, 16, 32])
        );
        // A heavy listener: big tiers, so every show plays at least every 4 days.
        assert_eq!(layout(Some(8.0), 33), (vec![8, 12], vec![1, 2, 4]));
        // Nothing known yet: three a drive.
        assert_eq!(layout(None, 10), (vec![3, 5], vec![1, 2, 4]));
        // Fewer shows than a drive holds: one tier, every day.
        assert_eq!(layout(Some(6.0), 4), (vec![], vec![1]));
    }

    #[test]
    fn fixed_tiers_in_the_settings_win() {
        let layout = Layout::new(&small_tiers(), Some(9.0), 100);
        assert_eq!(layout.sizes, [1, 2]);
        assert_eq!(layout.last_tier(), 2);
        assert_eq!(layout.every_days_for(9), 4);
        assert_eq!(
            layout.describe(),
            "A: 1 shows, every day; B: 2 shows, every 2 days; C: the rest, every 4 days"
        );
    }

    #[test]
    fn the_rotation_sizes_its_tiers_from_the_capacity() {
        let settings = RotationConfig {
            minutes: 600,
            ..settings()
        };
        let rotation = rotate(
            &mut five_shows(),
            &settings,
            &[],
            None,
            today(),
            Some(1.0),
            None,
        )
        .unwrap();
        // One a drive: A 1, B 2, C the rest, as with `small_tiers`.
        let letters: Vec<char> = tiers(&rotation).into_iter().map(|(_, t)| t).collect();
        assert_eq!(letters, ['C', 'C', 'B', 'B', 'A']);
    }

    #[test]
    fn each_tier_plays_at_its_own_pace() {
        let mut fake = five_shows();
        let first = run(&mut fake, &small_tiers(), None);
        // Played the day before yesterday, everything heard as before.
        let mut previous = first.state.clone();
        for memory in previous.shows.values_mut() {
            memory.offered = None;
            memory.last_included_day = Some(today() - 1);
        }
        let rotation = run(&mut fake, &small_tiers(), Some(&previous));
        assert_eq!(chosen(&rotation), ["s9/e0"]);
        assert!(
            rotation
                .report
                .iter()
                .any(|line| line.contains("plays every 2 days"))
        );

        for memory in previous.shows.values_mut() {
            memory.last_included_day = Some(today() - 2);
        }
        let rotation = run(&mut fake, &small_tiers(), Some(&previous));
        assert_eq!(chosen(&rotation), ["s9/e0", "s7/e0", "s5/e0"]);
    }

    #[test]
    fn tiers_are_kept_for_a_week_then_ranked_again() {
        let mut fake = five_shows();
        let mut previous = run(&mut fake, &small_tiers(), None).state;
        // Say s0 had been the favourite at the last ranking, three days ago.
        previous.ranked_day = Some(today() - 3);
        previous.shows.get_mut("s0").unwrap().tier = Some(0);
        previous.shows.get_mut("s9").unwrap().tier = Some(2);
        for memory in previous.shows.values_mut() {
            memory.offered = None;
        }

        let rotation = run(&mut fake, &small_tiers(), Some(&previous));
        assert_eq!(rotation.state.shows["s0"].tier, Some(0));
        assert_eq!(rotation.state.ranked_day, Some(today() - 3));
        assert!(
            !rotation
                .report
                .iter()
                .any(|line| line.contains("Tiers updated"))
        );

        previous.ranked_day = Some(today() - 7);
        let rotation = run(&mut fake, &small_tiers(), Some(&previous));
        assert_eq!(rotation.state.shows["s0"].tier, Some(2));
        assert_eq!(rotation.state.shows["s9"].tier, Some(0));
    }

    #[test]
    fn a_show_followed_since_the_ranking_waits_in_the_last_tier() {
        let mut fake = five_shows();
        let mut previous = run(&mut fake, &small_tiers(), None).state;
        previous.shows.remove("s9");
        for memory in previous.shows.values_mut() {
            memory.offered = None;
        }
        let rotation = run(&mut fake, &small_tiers(), Some(&previous));
        assert_eq!(
            rotation
                .report
                .iter()
                .filter(|l| l.starts_with("Show s9"))
                .count(),
            1
        );
        assert!(
            rotation
                .report
                .iter()
                .any(|l| l.starts_with("Show s9 (tier C"))
        );
    }

    #[test]
    fn long_episodes_come_only_from_tier_a() {
        let mut fake = Fake {
            followed: vec![
                (show("fan", "", "it"), episodes("fan", 7, 9, 50)),
                (show("meh", "", "it"), episodes("meh", 7, 2, 50)),
            ],
            ..Fake::default()
        };
        let settings = RotationConfig {
            tiers: Some(vec![1]),
            every_days: Some(vec![1, 1]),
            minutes: 120,
            ..settings()
        };
        let rotation = run(&mut fake, &settings, None);
        assert_eq!(chosen(&rotation), ["fan/e0"]);
        assert!(
            rotation
                .report
                .iter()
                .any(|line| line.contains("long for a show outside tier A"))
        );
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
        let rotation = run(&mut fake, &small_tiers(), Some(&previous));
        // Now in tier B, which plays every 2 days.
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
        let error = rotate(&mut fake, &settings(), &[], None, today(), None, None).unwrap_err();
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
