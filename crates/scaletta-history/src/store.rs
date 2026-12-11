use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, params};
use scaletta_core::{Play, parse_timestamp_ms};

use crate::error::{Error, Result};
use crate::period::Period;

/// One row per play. A play is identified by when it happened and which
/// track it was, so recording the same play twice changes nothing.
///
/// `artists` holds the names as a JSON list, for example `["A","B"]`.
/// SQLite can take such a list apart inside a query (`json_each`), which is
/// how plays are counted per artist without a second table.
const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS plays (
        played_at_ms INTEGER NOT NULL,
        track_uri    TEXT    NOT NULL,
        track_name   TEXT    NOT NULL,
        artists      TEXT    NOT NULL,
        album        TEXT,
        duration_ms  INTEGER NOT NULL,
        PRIMARY KEY (played_at_ms, track_uri)
    );
";

/// The condition every report shares: plays inside a range of time.
const IN_PERIOD: &str = "played_at_ms >= ?1 AND played_at_ms < ?2";

/// The listening history: an SQLite database in a single file.
pub struct Store {
    connection: Connection,
}

/// The totals for a period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub plays: u64,
    /// How many different tracks were played.
    pub tracks: u64,
    /// How many different artists were heard.
    pub artists: u64,
    /// The lengths of all played tracks added up. Spotify does not say how
    /// much of each track was heard, so this counts every play in full.
    pub duration_ms: u64,
    /// The day of the first and of the last play, as `2026-12-08`.
    pub first_day: Option<String>,
    pub last_day: Option<String>,
}

/// A track or an artist with how often it was played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranked {
    pub name: String,
    pub plays: u64,
}

/// A play as it is kept in the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPlay {
    /// When it was played, in UTC, as `2026-12-08 19:04`.
    pub played_at: String,
    pub track: String,
    pub artists: Vec<String>,
}

impl Store {
    /// Opens the history file, creating it (and its folder) on first use.
    pub fn open(path: &Path) -> Result<Self> {
        let failed = |source| Error::Open {
            path: path.to_path_buf(),
            source,
        };

        let is_new = !path.exists();
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(|source| scaletta_core::Error::File {
                action: "create",
                path: folder.to_path_buf(),
                source,
            })?;
        }

        let connection = Connection::open(path).map_err(failed)?;
        if is_new {
            make_private(path);
        }
        Store::prepare(connection).map_err(failed)
    }

    /// A history that lives in memory and is gone when dropped. For tests.
    pub fn open_in_memory() -> Result<Self> {
        Ok(Store::prepare(Connection::open_in_memory()?)?)
    }

    fn prepare(connection: Connection) -> rusqlite::Result<Self> {
        // If another scaletta is writing, wait a little instead of failing.
        connection.busy_timeout(Duration::from_secs(10))?;
        connection.execute_batch(SCHEMA)?;
        Ok(Store { connection })
    }

    /// Adds plays to the history and returns how many were not in it yet.
    ///
    /// Either the whole batch is stored or none of it: the inserts happen
    /// in one transaction, and every timestamp is checked before it starts.
    pub fn record(&mut self, plays: &[Play]) -> Result<usize> {
        let mut rows = Vec::with_capacity(plays.len());
        for play in plays {
            let played_at_ms = parse_timestamp_ms(&play.played_at)
                .ok_or_else(|| Error::BadTimestamp(play.played_at.clone()))?;
            rows.push((played_at_ms, play));
        }

        let transaction = self.connection.transaction()?;
        let mut added = 0;
        {
            // `OR IGNORE` skips a play that is already there, which the
            // primary key detects. The braces end the statement's borrow of
            // the transaction before it is committed.
            let mut insert = transaction.prepare(
                "INSERT OR IGNORE INTO plays
                     (played_at_ms, track_uri, track_name, artists, album, duration_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (played_at_ms, play) in rows {
                let artists = serde_json::json!(play.track.artists).to_string();
                let duration_ms = i64::try_from(play.duration_ms).unwrap_or(i64::MAX);
                // `execute` returns the number of rows it changed: 1 or 0.
                added += insert.execute(params![
                    played_at_ms,
                    play.track.uri,
                    play.track.name,
                    artists,
                    play.album,
                    duration_ms,
                ])?;
            }
        }
        transaction.commit()?;
        Ok(added)
    }

    /// How many plays are on record in total.
    pub fn count(&self) -> Result<u64> {
        let count: i64 = self
            .connection
            .query_row("SELECT COUNT(*) FROM plays", [], |row| row.get(0))?;
        Ok(unsigned(count))
    }

    /// The totals for a period. `now_ms` is the current time, which a
    /// period such as "the last 30 days" is measured from.
    pub fn summary(&self, period: &Period, now_ms: i64) -> Result<Summary> {
        let (from, to) = period.range_ms(now_ms);

        let (plays, tracks, duration_ms, first_day, last_day) = self.connection.query_row(
            &format!(
                "SELECT COUNT(*),
                        COUNT(DISTINCT track_uri),
                        COALESCE(SUM(duration_ms), 0),
                        strftime('%Y-%m-%d', MIN(played_at_ms) / 1000, 'unixepoch'),
                        strftime('%Y-%m-%d', MAX(played_at_ms) / 1000, 'unixepoch')
                 FROM plays WHERE {IN_PERIOD}"
            ),
            params![from, to],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            },
        )?;

        let artists: i64 = self.connection.query_row(
            &format!(
                "SELECT COUNT(DISTINCT artist.value)
                 FROM plays, json_each(plays.artists) AS artist WHERE {IN_PERIOD}"
            ),
            params![from, to],
            |row| row.get(0),
        )?;

        Ok(Summary {
            plays: unsigned(plays),
            tracks: unsigned(tracks),
            artists: unsigned(artists),
            duration_ms: unsigned(duration_ms),
            first_day,
            last_day,
        })
    }

    /// The most played tracks of a period, most played first. Tracks with
    /// the same count are ordered by which was played most recently.
    pub fn top_tracks(&self, period: &Period, now_ms: i64, limit: usize) -> Result<Vec<Ranked>> {
        let (from, to) = period.range_ms(now_ms);
        let mut statement = self.connection.prepare(&format!(
            "SELECT track_name, artists, COUNT(*) AS plays
             FROM plays WHERE {IN_PERIOD}
             GROUP BY track_uri
             ORDER BY plays DESC, MAX(played_at_ms) DESC
             LIMIT ?3"
        ))?;
        let rows = statement.query_map(params![from, to, as_limit(limit)], |row| {
            let track: String = row.get(0)?;
            let artists: String = row.get(1)?;
            let plays: i64 = row.get(2)?;
            Ok(Ranked {
                name: describe(&track, &artist_names(&artists)),
                plays: unsigned(plays),
            })
        })?;
        // `collect` turns the rows, each of which may have failed, into one
        // result: all of them, or the first error.
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The most played artists of a period. Every artist credited on a
    /// track counts as played when the track is.
    pub fn top_artists(&self, period: &Period, now_ms: i64, limit: usize) -> Result<Vec<Ranked>> {
        let (from, to) = period.range_ms(now_ms);
        let mut statement = self.connection.prepare(&format!(
            "SELECT artist.value, COUNT(*) AS plays
             FROM plays, json_each(plays.artists) AS artist WHERE {IN_PERIOD}
             GROUP BY artist.value
             ORDER BY plays DESC, artist.value
             LIMIT ?3"
        ))?;
        let rows = statement.query_map(params![from, to, as_limit(limit)], |row| {
            Ok(Ranked {
                name: row.get(0)?,
                plays: unsigned(row.get(1)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The URIs of every track played at or after `from_ms`.
    pub fn played_since(&self, from_ms: i64) -> Result<HashSet<String>> {
        let mut statement = self
            .connection
            .prepare("SELECT DISTINCT track_uri FROM plays WHERE played_at_ms >= ?1")?;
        let rows = statement.query_map(params![from_ms], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The latest plays on record, newest first.
    pub fn recent(&self, limit: usize) -> Result<Vec<StoredPlay>> {
        let mut statement = self.connection.prepare(
            "SELECT strftime('%Y-%m-%d %H:%M', played_at_ms / 1000, 'unixepoch'),
                    track_name, artists
             FROM plays ORDER BY played_at_ms DESC LIMIT ?1",
        )?;
        let rows = statement.query_map(params![as_limit(limit)], |row| {
            let artists: String = row.get(2)?;
            Ok(StoredPlay {
                played_at: row.get(0)?,
                track: row.get(1)?,
                artists: artist_names(&artists),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// Listening history is personal, so the file is readable only by its
/// owner. This applies on Unix; other systems keep their defaults.
fn make_private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Best effort: a failure here leaves a working, less private file.
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Reads the stored JSON list of artist names back into a list.
fn artist_names(json: &str) -> Vec<String> {
    serde_json::from_str(json).unwrap_or_default()
}

/// A track with its artists, as shown in a report.
fn describe(track: &str, artists: &[String]) -> String {
    if artists.is_empty() {
        track.to_string()
    } else {
        format!("{track} — {}", artists.join(", "))
    }
}

/// SQLite counts with signed numbers; a count is never negative.
fn unsigned(count: i64) -> u64 {
    u64::try_from(count).unwrap_or(0)
}

fn as_limit(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scaletta_core::Track;

    fn play(played_at: &str, track: &str, artists: &[&str]) -> Play {
        Play {
            played_at: played_at.to_string(),
            track: Track {
                uri: format!("spotify:track:{track}"),
                name: track.to_string(),
                artists: artists.iter().map(|artist| artist.to_string()).collect(),
                isrc: None,
            },
            album: Some("Album".to_string()),
            duration_ms: 180_000,
            context_uri: None,
        }
    }

    /// A small history: four plays over two months.
    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        let added = store
            .record(&[
                play("2026-11-30T23:59:59.000Z", "Old", &["Ann"]),
                play("2026-12-01T08:00:00.000Z", "Hit", &["Ann", "Bob"]),
                play("2026-12-02T08:00:00.000Z", "Other", &["Bob"]),
                play("2026-12-03T08:00:00.500Z", "Hit", &["Ann", "Bob"]),
            ])
            .unwrap();
        assert_eq!(added, 4);
        store
    }

    fn at(text: &str) -> i64 {
        parse_timestamp_ms(text).unwrap()
    }

    const DECEMBER: Period = Period::Month {
        year: 2026,
        month: 12,
    };

    #[test]
    fn recording_the_same_plays_again_adds_nothing() {
        let mut store = store();
        let again = [
            play("2026-12-03T08:00:00.500Z", "Hit", &["Ann", "Bob"]),
            play("2026-12-04T09:00:00.000Z", "New", &["Cy"]),
        ];

        assert_eq!(store.record(&again).unwrap(), 1);
        assert_eq!(store.record(&again).unwrap(), 0);
        assert_eq!(store.count().unwrap(), 5);
    }

    #[test]
    fn the_same_track_at_another_time_is_another_play() {
        let mut store = store();
        let later = [play("2026-12-03T09:00:00.000Z", "Hit", &["Ann", "Bob"])];
        assert_eq!(store.record(&later).unwrap(), 1);
    }

    #[test]
    fn a_batch_with_an_unreadable_time_stores_nothing() {
        let mut store = store();
        let batch = [
            play("2026-12-05T10:00:00.000Z", "Fine", &["Ann"]),
            play("yesterday", "Broken", &["Ann"]),
        ];

        let error = store.record(&batch).unwrap_err();
        assert!(
            matches!(error, Error::BadTimestamp(ref text) if text == "yesterday"),
            "{error}"
        );
        assert_eq!(store.count().unwrap(), 4);
    }

    #[test]
    fn summary_covers_only_the_period() {
        let store = store();

        let december = store.summary(&DECEMBER, 0).unwrap();
        assert_eq!(
            december,
            Summary {
                plays: 3,
                tracks: 2,
                artists: 2,
                duration_ms: 540_000,
                first_day: Some("2026-12-01".to_string()),
                last_day: Some("2026-12-03".to_string()),
            }
        );

        let everything = store.summary(&Period::All, 0).unwrap();
        assert_eq!(everything.plays, 4);
        assert_eq!(everything.tracks, 3);
        assert_eq!(everything.first_day.as_deref(), Some("2026-11-30"));
    }

    #[test]
    fn an_empty_period_is_all_zeroes() {
        let summary = store().summary(&Period::Year(1999), 0).unwrap();
        assert_eq!(
            summary,
            Summary {
                plays: 0,
                tracks: 0,
                artists: 0,
                duration_ms: 0,
                first_day: None,
                last_day: None,
            }
        );
    }

    #[test]
    fn last_days_are_measured_from_now() {
        let store = store();
        let now = at("2026-12-03T12:00:00Z");

        // Two days back from noon on the 3rd reaches noon on the 1st.
        assert_eq!(store.summary(&Period::LastDays(2), now).unwrap().plays, 2);
        assert_eq!(store.summary(&Period::LastDays(30), now).unwrap().plays, 4);
    }

    #[test]
    fn top_tracks_are_ranked_by_plays_then_by_recency() {
        let store = store();

        let top = store.top_tracks(&Period::All, 0, 10).unwrap();
        let names: Vec<(&str, u64)> = top.iter().map(|r| (r.name.as_str(), r.plays)).collect();
        assert_eq!(
            names,
            [("Hit — Ann, Bob", 2), ("Other — Bob", 1), ("Old — Ann", 1)]
        );

        assert_eq!(store.top_tracks(&Period::All, 0, 1).unwrap().len(), 1);
    }

    #[test]
    fn every_credited_artist_counts() {
        let store = store();

        let top = store.top_artists(&DECEMBER, 0, 10).unwrap();
        let names: Vec<(&str, u64)> = top.iter().map(|r| (r.name.as_str(), r.plays)).collect();
        // Bob is on all three December plays; Ann only on the two of "Hit".
        assert_eq!(names, [("Bob", 3), ("Ann", 2)]);
    }

    #[test]
    fn played_since_gives_each_track_once() {
        let store = store();

        let since_december = store.played_since(at("2026-12-01T00:00:00Z")).unwrap();
        let mut uris: Vec<&str> = since_december.iter().map(String::as_str).collect();
        uris.sort();
        assert_eq!(uris, ["spotify:track:Hit", "spotify:track:Other"]);

        assert!(
            store
                .played_since(at("2027-01-01T00:00:00Z"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn recent_lists_the_newest_first() {
        let recent = store().recent(2).unwrap();

        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].played_at, "2026-12-03 08:00");
        assert_eq!(recent[0].track, "Hit");
        assert_eq!(recent[0].artists, ["Ann", "Bob"]);
        assert_eq!(recent[1].track, "Other");
    }

    #[test]
    fn the_history_survives_closing_and_reopening() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nested").join("history.db");

        let mut first = Store::open(&path).unwrap();
        first
            .record(&[play("2026-12-01T08:00:00Z", "Hit", &["Ann"])])
            .unwrap();
        drop(first);

        let mut second = Store::open(&path).unwrap();
        assert_eq!(second.count().unwrap(), 1);
        // And what was there is still recognised as already recorded.
        let again = [play("2026-12-01T08:00:00Z", "Hit", &["Ann"])];
        assert_eq!(second.record(&again).unwrap(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn the_history_file_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("history.db");
        Store::open(&path).unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_file_that_is_not_a_database_is_reported() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("history.db");
        std::fs::write(&path, "this is not a database, just some text in a file").unwrap();

        let error = Store::open(&path).err().unwrap();
        assert!(matches!(error, Error::Open { .. }), "{error}");
        assert!(error.to_string().contains("history.db"), "{error}");
    }
}
