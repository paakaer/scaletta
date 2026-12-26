//! How much of the Daily Drive the user actually gets through, and what
//! that means for the next one.
//!
//! Before a full run, the playlist the last run wrote is checked:
//!
//! - a song counts as heard when Spotify's list of recently played tracks
//!   has it, played from this playlist, after the playlist was written;
//! - an episode counts as heard when the user got some way into it.
//!
//! The furthest item heard is how far the user got. From the last few
//! drives the playlist is made longer (they reach the end) or shorter (they
//! stop well before it), and the number of episodes they get through sizes
//! the podcast tiers.
//!
//! Spotify keeps only the last 50 played tracks, and leaves out what is
//! playing at the moment, so a drive is judged the next morning, before
//! the new one is written.

use std::collections::HashSet;

use scaletta_core::parse_timestamp_ms;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::rotation::{Heard, heard};
use crate::source::Source;

/// How many drives are kept.
const KEPT: usize = 7;
/// How many of the latest drives the playlist length follows.
const LENGTH_WINDOW: usize = 3;
/// Reaching this share of the playlist on average makes it longer...
const GROW_FROM: f64 = 0.9;
/// ...by this much.
const GROW_BY: f64 = 1.15;
/// Stopping before this share makes it shorter, to what was reached plus
/// some room.
const SHRINK_BELOW: f64 = 0.75;
const ROOM: f64 = 1.1;
/// The length stays between half and twice what the settings ask for.
const FACTOR_MIN: f64 = 0.5;
const FACTOR_MAX: f64 = 2.0;

/// How far the user got in one drive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriveUse {
    /// The day the drive was written, counted from 1970.
    pub day: i64,
    /// How many items it held.
    pub items: usize,
    /// How many items in the furthest one heard was; 0 when nothing was.
    pub reached: usize,
    /// How many of its episodes were heard, at least in part.
    pub episodes_heard: usize,
    /// The length factor the drive was made with. Absent in files written
    /// before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub factor: Option<f64>,
}

impl DriveUse {
    fn was_used(&self) -> bool {
        self.reached > 0 && self.items > 0
    }

    fn share(&self) -> f64 {
        self.reached as f64 / self.items as f64
    }
}

/// Checks how far the user got in the playlist the last run wrote.
///
/// `items` are its URIs in playlist order, `written_at` when it was written
/// (seconds since 1970), `factor` the length factor it was made with and
/// `playlist_uri` the playlist as `spotify:playlist:<id>`.
pub fn measure(
    source: &mut impl Source,
    items: &[String],
    written_at: u64,
    factor: f64,
    playlist_uri: &str,
    market: Option<&str>,
) -> Result<DriveUse> {
    let since_ms = i64::try_from(written_at.saturating_mul(1000)).unwrap_or(i64::MAX);
    let played: HashSet<String> = source
        .recently_played()?
        .into_iter()
        .filter(|play| play.context_uri.as_deref() == Some(playlist_uri))
        .filter(|play| parse_timestamp_ms(&play.played_at).is_some_and(|at| at >= since_ms))
        .map(|play| play.track.uri)
        .collect();

    let mut reached = 0;
    let mut episodes_heard = 0;
    for (index, uri) in items.iter().enumerate() {
        let was_heard = if uri.starts_with("spotify:episode:") {
            let episode = source.episode(uri, market)?;
            let started = heard(&episode) != Heard::Untouched;
            episodes_heard += usize::from(started);
            started
        } else {
            played.contains(uri)
        };
        if was_heard {
            reached = index + 1;
        }
    }
    Ok(DriveUse {
        day: i64::try_from(written_at / 86_400).unwrap_or(i64::MAX),
        items: items.len(),
        reached,
        episodes_heard,
        factor: Some(factor),
    })
}

/// Adds a measured drive to the ones kept, oldest first.
///
/// Drives are kept one per day. A second run on the same day measures the
/// drive written earlier that day, often before any of it was played; that
/// "nothing heard" must not replace a drive that was listened to.
pub fn remember(mut uses: Vec<DriveUse>, new: DriveUse) -> Vec<DriveUse> {
    let listened_same_day = uses
        .iter()
        .any(|kept| kept.day == new.day && kept.was_used());
    if listened_same_day && !new.was_used() {
        return uses;
    }
    uses.retain(|kept| kept.day != new.day);
    uses.push(new);
    let extra = uses.len().saturating_sub(KEPT);
    uses.drain(..extra);
    uses
}

/// The new length factor, from the last drives that were listened to. Days
/// nothing was heard do not count.
///
/// The length follows how much of the settings' length the user actually
/// got through: each drive's share reached times the factor it was made
/// with. This used to scale the current factor by the share instead, so a
/// short drive cut the length again on each of the next three runs.
/// `factor` stands in for drives that do not say what they were made with.
pub fn adjust(factor: f64, uses: &[DriveUse]) -> f64 {
    let recent: Vec<&DriveUse> = uses
        .iter()
        .rev()
        .filter(|drive| drive.was_used())
        .take(LENGTH_WINDOW)
        .collect();
    if recent.is_empty() {
        return factor;
    }
    let count = recent.len() as f64;
    let share = recent.iter().map(|drive| drive.share()).sum::<f64>() / count;
    let got_through = recent
        .iter()
        .map(|drive| drive.share() * drive.factor.unwrap_or(factor))
        .sum::<f64>()
        / count;
    let adjusted = if share >= GROW_FROM {
        got_through * GROW_BY
    } else if share < SHRINK_BELOW {
        got_through * ROOM
    } else {
        factor
    };
    adjusted.clamp(FACTOR_MIN, FACTOR_MAX)
}

/// How many episodes the user gets through in a drive, on average over the
/// drives kept that were listened to. `None` before any was.
pub fn capacity(uses: &[DriveUse]) -> Option<f64> {
    let used: Vec<&DriveUse> = uses.iter().filter(|drive| drive.was_used()).collect();
    if used.is_empty() {
        return None;
    }
    Some(
        used.iter()
            .map(|drive| drive.episodes_heard as f64)
            .sum::<f64>()
            / used.len() as f64,
    )
}

/// `count` scaled by `factor`, never below `floor` unless `count` is 0.
pub fn scaled(count: usize, factor: f64, floor: usize) -> usize {
    if count == 0 {
        return 0;
    }
    // Counts here are a few hundred at most, so the casts are exact.
    ((count as f64 * factor).round() as usize).max(floor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive(day: i64, items: usize, reached: usize, episodes: usize) -> DriveUse {
        DriveUse {
            day,
            items,
            reached,
            episodes_heard: episodes,
            factor: None,
        }
    }

    #[test]
    fn grows_when_the_end_is_reached_and_shrinks_when_it_is_not() {
        let full = [drive(1, 30, 30, 4), drive(2, 30, 30, 4)];
        assert!((adjust(1.0, &full) - 1.15).abs() < 1e-9);

        // 20 of 30 three days running: down to 2/3, plus 10% room.
        let short = [
            drive(1, 30, 20, 2),
            drive(2, 30, 20, 2),
            drive(3, 30, 20, 2),
        ];
        assert!((adjust(1.0, &short) - 20.0 / 30.0 * 1.1).abs() < 1e-9);

        let middle = [drive(1, 30, 24, 2)];
        assert_eq!(adjust(1.3, &middle), 1.3);
    }

    #[test]
    fn a_short_drive_shortens_the_next_ones_once() {
        // One drive made at full length, stopped at 15 of 30.
        let mut short = drive(1, 30, 15, 2);
        short.factor = Some(1.0);
        let first = adjust(1.0, std::slice::from_ref(&short));
        assert!((first - 0.55).abs() < 1e-9, "{first}");
        // The next runs see the same drive again: the length holds instead
        // of halving again.
        assert!((adjust(first, std::slice::from_ref(&short)) - first).abs() < 1e-9);

        // The shorter drives are then got through: the length grows again.
        let whole = |day| DriveUse {
            factor: Some(first),
            ..drive(day, 17, 17, 1)
        };
        let after = adjust(first, &[short, whole(2), whole(3), whole(4)]);
        assert!((after - first * 1.15).abs() < 1e-9, "{after}");
    }

    #[test]
    fn days_off_do_not_count_and_only_the_last_three_drives_do() {
        let uses = [
            drive(1, 30, 10, 1),
            drive(2, 30, 30, 3),
            drive(3, 30, 30, 3),
            drive(4, 30, 0, 0),
            drive(5, 30, 30, 3),
        ];
        assert!((adjust(1.0, &uses) - 1.15).abs() < 1e-9);
        assert_eq!(adjust(1.0, &[drive(1, 30, 0, 0)]), 1.0);
    }

    #[test]
    fn the_length_stays_between_half_and_double() {
        assert_eq!(adjust(1.9, &[drive(1, 10, 10, 1)]), 2.0);
        assert_eq!(adjust(0.6, &[drive(1, 10, 1, 0)]), 0.5);
    }

    #[test]
    fn capacity_is_the_episodes_heard_per_listened_drive() {
        assert_eq!(capacity(&[]), None);
        assert_eq!(capacity(&[drive(1, 30, 0, 0)]), None);
        let uses = [drive(1, 30, 30, 6), drive(2, 30, 0, 0), drive(3, 30, 10, 2)];
        assert_eq!(capacity(&uses), Some(4.0));
    }

    #[test]
    fn keeps_a_week_of_drives_one_per_day() {
        let mut uses = Vec::new();
        for day in 0..10 {
            uses = remember(uses, drive(day, 10, 5, 1));
        }
        uses = remember(uses, drive(9, 10, 9, 2));
        assert_eq!(uses.len(), 7);
        assert_eq!(uses[0].day, 3);
        assert_eq!(uses.last().unwrap().reached, 9);
    }

    #[test]
    fn an_unheard_rerun_keeps_the_drive_listened_to_that_day() {
        let uses = remember(Vec::new(), drive(5, 24, 22, 5));
        let uses = remember(uses, drive(5, 18, 0, 0));
        assert_eq!(uses, vec![drive(5, 24, 22, 5)]);
        // One that was listened to does replace it.
        let uses = remember(uses, drive(5, 18, 10, 1));
        assert_eq!(uses, vec![drive(5, 18, 10, 1)]);
    }

    #[test]
    fn scaling_keeps_a_floor_but_leaves_zero_alone() {
        assert_eq!(scaled(30, 0.5, 5), 15);
        assert_eq!(scaled(6, 0.5, 5), 5);
        assert_eq!(scaled(0, 2.0, 5), 0);
        assert_eq!(scaled(19, 1.15, 1), 22);
    }
}
