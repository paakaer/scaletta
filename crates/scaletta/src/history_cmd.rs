use anyhow::Result;
use clap::{Args, Subcommand};
use scaletta_core::{Error, RECENTLY_PLAYED_MAX, unix_now};
use scaletta_history::{Period, Ranked, Store, StoredPlay, Summary};

use crate::{session, ui};

/// The file the listening history is kept in, inside scaletta's folder.
pub const HISTORY_FILE: &str = "history.db";

#[derive(Debug, Subcommand)]
pub enum HistoryCommand {
    /// Fetch the tracks you played last and add the new ones to the history.
    /// Spotify keeps only the last 50, so run this on a schedule.
    Sync,

    /// Show what you listened to: totals, top tracks and top artists.
    Stats(StatsArgs),

    /// List the latest plays on record.
    Recent {
        /// How many plays to list.
        #[arg(long, default_value_t = 20)]
        count: usize,
    },
}

#[derive(Debug, Args)]
pub struct StatsArgs {
    /// Cover the last so many days. This is the default, with 30 days.
    #[arg(long, value_name = "DAYS", group = "period")]
    days: Option<u32>,

    /// Cover one month, written like 2026-12.
    #[arg(long, value_name = "YYYY-MM", group = "period", value_parser = month_argument)]
    month: Option<Period>,

    /// Cover one year, written like 2026.
    #[arg(long, value_name = "YYYY", group = "period", value_parser = year_argument)]
    year: Option<Period>,

    /// Cover everything on record.
    #[arg(long, group = "period")]
    all: bool,

    /// How many tracks and artists to list.
    #[arg(long, default_value_t = 10)]
    top: usize,
}

impl StatsArgs {
    /// The period the options ask for. They exclude each other, so at most
    /// one is set.
    fn period(&self) -> Period {
        if self.all {
            Period::All
        } else if let Some(period) = self.month.or(self.year) {
            period
        } else {
            Period::LastDays(self.days.unwrap_or(30))
        }
    }
}

fn month_argument(text: &str) -> Result<Period, String> {
    Period::month(text).map_err(|error| error.to_string())
}

fn year_argument(text: &str) -> Result<Period, String> {
    Period::year(text).map_err(|error| error.to_string())
}

pub fn run(command: HistoryCommand) -> Result<()> {
    match command {
        HistoryCommand::Sync => sync(),
        HistoryCommand::Stats(args) => {
            let store = open_store()?;
            let period = args.period();
            let now_ms = now_ms();
            print!(
                "{}",
                report(
                    &period,
                    &store.summary(&period, now_ms)?,
                    &store.top_tracks(&period, now_ms, args.top)?,
                    &store.top_artists(&period, now_ms, args.top)?,
                )
            );
            Ok(())
        }
        HistoryCommand::Recent { count } => {
            print!("{}", recent_listing(&open_store()?.recent(count)?));
            Ok(())
        }
    }
}

/// Fetches the latest plays from Spotify and stores the ones not yet known.
fn sync() -> Result<()> {
    let (paths, config) = session::load_config()?;
    let mut client = session::client(&config.spotify, &paths)?;
    if !client.is_user() {
        return Err(Error::NotLoggedIn.into());
    }

    let plays = ui::while_waiting("Fetching your recent plays from Spotify...", || {
        client.recently_played(RECENTLY_PLAYED_MAX)
    })?;
    let mut store = Store::open(&paths.file(HISTORY_FILE))?;
    let known_before = store.count()?;
    let added = store.record(&plays)?;

    println!(
        "{}",
        ui::success(&format!(
            "Recorded {added} new plays. The history now holds {}.",
            store.count()?
        ))
    );
    if may_have_missed_plays(known_before, plays.len(), added) {
        println!(
            "{}",
            ui::note(&format!(
                "every play Spotify returned was new, so earlier ones may have been \
                 missed. Spotify keeps only the last {RECENTLY_PLAYED_MAX}; sync more often."
            ))
        );
    }
    Ok(())
}

/// Whether plays could have been lost between the last sync and this one.
///
/// Spotify returns at most 50 plays. If all 50 were new, there is no
/// overlap with what was recorded before, so there may have been more than
/// 50 in between. On the very first sync there is nothing to overlap with.
fn may_have_missed_plays(known_before: u64, fetched: usize, added: usize) -> bool {
    known_before > 0 && fetched == usize::from(RECENTLY_PLAYED_MAX) && added == fetched
}

fn open_store() -> Result<Store> {
    let paths = scaletta_core::Paths::locate()?;
    Ok(Store::open(&paths.file(HISTORY_FILE))?)
}

fn now_ms() -> i64 {
    i64::try_from(unix_now())
        .unwrap_or(i64::MAX)
        .saturating_mul(1000)
}

/// The report for a period as text.
fn report(period: &Period, summary: &Summary, tracks: &[Ranked], artists: &[Ranked]) -> String {
    let mut text = format!("{period} (times in UTC)\n");
    if summary.plays == 0 {
        text.push_str("  No plays on record for this period.\n");
        text.push_str("  `scaletta history sync` records what you played last.\n");
        return text;
    }

    text.push_str(&format!(
        "  {} plays of {} different tracks by {} artists\n",
        summary.plays, summary.tracks, summary.artists
    ));
    text.push_str(&format!(
        "  About {} of music, counting every track at full length\n",
        hours_and_minutes(summary.duration_ms)
    ));
    if let (Some(first), Some(last)) = (&summary.first_day, &summary.last_day) {
        text.push_str(&format!("  First play {first}, last play {last}\n"));
    }

    text.push_str("\nTop tracks\n");
    text.push_str(&ranking(tracks));
    text.push_str("\nTop artists\n");
    text.push_str(&ranking(artists));
    text
}

fn ranking(entries: &[Ranked]) -> String {
    let mut text = String::new();
    for (index, entry) in entries.iter().enumerate() {
        let plays = if entry.plays == 1 { "play" } else { "plays" };
        text.push_str(&format!(
            "{:>3}. {}  ({} {plays})\n",
            index + 1,
            entry.name,
            entry.plays
        ));
    }
    text
}

fn recent_listing(plays: &[StoredPlay]) -> String {
    if plays.is_empty() {
        return "No plays on record yet. `scaletta history sync` records what you played last.\n"
            .to_string();
    }
    let mut text = String::from("Times in UTC\n");
    for play in plays {
        text.push_str(&format!("  {}  {}", play.played_at, play.track));
        if !play.artists.is_empty() {
            text.push_str(&format!(" — {}", play.artists.join(", ")));
        }
        text.push('\n');
    }
    text
}

/// A length of time in words, for example `3 hours 5 minutes`.
fn hours_and_minutes(duration_ms: u64) -> String {
    let minutes = duration_ms / 60_000;
    let (hours, minutes) = (minutes / 60, minutes % 60);
    let unit = |count: u64, name: &str| {
        if count == 1 {
            format!("1 {name}")
        } else {
            format!("{count} {name}s")
        }
    };
    if hours == 0 {
        unit(minutes, "minute")
    } else {
        format!("{} {}", unit(hours, "hour"), unit(minutes, "minute"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;
    use crate::tests::parse;

    fn stats(arguments: &[&str]) -> Result<StatsArgs, clap::Error> {
        let mut all = vec!["history", "stats"];
        all.extend(arguments);
        match parse(&all)?.command {
            Command::History(HistoryCommand::Stats(args)) => Ok(args),
            _ => panic!("parsed as a different command"),
        }
    }

    #[test]
    fn stats_cover_the_last_30_days_unless_told_otherwise() {
        assert_eq!(stats(&[]).unwrap().period(), Period::LastDays(30));
        assert_eq!(
            stats(&["--days", "7"]).unwrap().period(),
            Period::LastDays(7)
        );
        assert_eq!(stats(&["--all"]).unwrap().period(), Period::All);
        assert_eq!(
            stats(&["--year", "2026"]).unwrap().period(),
            Period::Year(2026)
        );
        assert_eq!(
            stats(&["--month", "2026-12"]).unwrap().period(),
            Period::Month {
                year: 2026,
                month: 12
            }
        );
    }

    #[test]
    fn only_one_period_may_be_given() {
        assert!(stats(&["--days", "7", "--all"]).is_err());
        assert!(stats(&["--month", "2026-12", "--year", "2026"]).is_err());
    }

    #[test]
    fn a_badly_written_month_is_explained() {
        let error = stats(&["--month", "december"]).unwrap_err();
        assert!(error.to_string().contains("for example 2026-12"), "{error}");
    }

    #[test]
    fn report_shows_totals_and_rankings() {
        let summary = Summary {
            plays: 3,
            tracks: 2,
            artists: 2,
            duration_ms: 3 * 3_600_000 + 5 * 60_000,
            first_day: Some("2026-12-01".to_string()),
            last_day: Some("2026-12-03".to_string()),
        };
        let tracks = [
            Ranked {
                name: "Hit — Ann, Bob".to_string(),
                plays: 2,
            },
            Ranked {
                name: "Other — Bob".to_string(),
                plays: 1,
            },
        ];
        let artists = [Ranked {
            name: "Bob".to_string(),
            plays: 3,
        }];

        assert_eq!(
            report(&Period::LastDays(30), &summary, &tracks, &artists),
            "The last 30 days (times in UTC)\n\
             \x20 3 plays of 2 different tracks by 2 artists\n\
             \x20 About 3 hours 5 minutes of music, counting every track at full length\n\
             \x20 First play 2026-12-01, last play 2026-12-03\n\
             \n\
             Top tracks\n\
             \x20 1. Hit — Ann, Bob  (2 plays)\n\
             \x20 2. Other — Bob  (1 play)\n\
             \n\
             Top artists\n\
             \x20 1. Bob  (3 plays)\n"
        );
    }

    #[test]
    fn an_empty_period_says_how_to_fill_it() {
        let empty = Summary {
            plays: 0,
            tracks: 0,
            artists: 0,
            duration_ms: 0,
            first_day: None,
            last_day: None,
        };
        let text = report(&Period::All, &empty, &[], &[]);
        assert!(text.contains("No plays on record"), "{text}");
        assert!(text.contains("scaletta history sync"), "{text}");
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(hours_and_minutes(0), "0 minutes");
        assert_eq!(hours_and_minutes(60_000), "1 minute");
        assert_eq!(hours_and_minutes(59 * 60_000), "59 minutes");
        assert_eq!(hours_and_minutes(61 * 60_000), "1 hour 1 minute");
        assert_eq!(hours_and_minutes(25 * 3_600_000), "25 hours 0 minutes");
    }

    #[test]
    fn a_full_batch_of_new_plays_means_some_may_be_missing() {
        // All 50 were new and there was a history before: a gap is possible.
        assert!(may_have_missed_plays(120, 50, 50));
        // Some overlap with what was known: nothing was missed.
        assert!(!may_have_missed_plays(120, 50, 49));
        // Fewer than 50 came back: that is everything there was.
        assert!(!may_have_missed_plays(120, 30, 30));
        // The first sync has nothing to overlap with.
        assert!(!may_have_missed_plays(0, 50, 50));
    }

    #[test]
    fn recent_listing_shows_time_track_and_artists() {
        let plays = [StoredPlay {
            played_at: "2026-12-03 08:00".to_string(),
            track: "Hit".to_string(),
            artists: vec!["Ann".to_string(), "Bob".to_string()],
        }];
        assert_eq!(
            recent_listing(&plays),
            "Times in UTC\n  2026-12-03 08:00  Hit — Ann, Bob\n"
        );
        assert!(recent_listing(&[]).contains("No plays on record yet"));
    }
}
