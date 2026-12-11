use std::collections::HashSet;

use anyhow::Result;
use clap::Subcommand;
use scaletta_core::{DAY_MS, Error, Paths, TimeRange, Track, unix_now};
use scaletta_history::Store;
use scaletta_playlists::Rng;
use scaletta_playlists::rediscover::{POOL, RediscoverConfig, forgotten};

use crate::history_cmd::HISTORY_FILE;
use crate::{session, ui};

#[derive(Debug, Subcommand)]
pub enum RediscoverCommand {
    /// Fill a playlist with all-time favourites you have stopped playing.
    Run {
        /// Show what the playlist would contain, without changing it.
        #[arg(long)]
        dry_run: bool,
    },
}

pub fn run(command: RediscoverCommand) -> Result<()> {
    let RediscoverCommand::Run { dry_run } = command;

    let (paths, config) = session::load_config()?;
    let settings = RediscoverConfig::from_config(&config)?;
    let mut client = session::client(&config.spotify, &paths)?;
    // Top tracks are personal, so even a dry run needs the login.
    if !client.is_user() {
        return Err(Error::NotLoggedIn.into());
    }

    let (all_time, current) = ui::while_waiting("Asking Spotify for your top tracks...", || {
        Ok::<_, Error>((
            client.top_tracks(TimeRange::Long, POOL)?,
            client.top_tracks(settings.missing_from, POOL)?,
        ))
    })?;
    let played_lately = played_lately(&paths, settings.quiet_days)?;
    match &played_lately {
        Some(played) => println!(
            "The listening history rules out {} tracks played in the last {} days.",
            played.len(),
            settings.quiet_days
        ),
        None => println!("No listening history is used; only your top tracks are compared."),
    }

    let tracks = forgotten(
        all_time,
        &current,
        &played_lately.unwrap_or_default(),
        settings.songs,
        settings.shuffle,
        &mut Rng::new(),
    );
    if tracks.is_empty() {
        println!(
            "No forgotten favourites: you still play everything among your all-time \
             top tracks. The playlist was left as it is."
        );
        return Ok(());
    }
    print!("{}", track_list(&tracks));

    if dry_run {
        println!("{}", ui::dry_run("the playlist was not changed."));
    } else {
        let uris: Vec<String> = tracks.into_iter().map(|track| track.uri).collect();
        ui::while_waiting("Updating the playlist on Spotify...", || {
            client.replace_playlist_items(&settings.playlist, &uris)
        })?;
        println!(
            "{}",
            ui::success(&format!(
                "The playlist on Spotify now has these {} songs.",
                uris.len()
            ))
        );
    }
    Ok(())
}

/// The tracks the listening history shows as played in the last
/// `quiet_days` days. Returns `None` when the history is not to be used:
/// the setting is 0, or nothing has been recorded yet.
fn played_lately(paths: &Paths, quiet_days: u32) -> Result<Option<HashSet<String>>> {
    let file = paths.file(HISTORY_FILE);
    // Checked first, because opening the history would create the file.
    if quiet_days == 0 || !file.exists() {
        return Ok(None);
    }
    let now_ms = i64::try_from(unix_now())
        .unwrap_or(i64::MAX)
        .saturating_mul(1000);
    let from_ms = now_ms - i64::from(quiet_days) * DAY_MS;
    Ok(Some(Store::open(&file)?.played_since(from_ms)?))
}

/// One numbered line per track.
pub fn track_list(tracks: &[Track]) -> String {
    let mut text = String::new();
    for (index, track) in tracks.iter().enumerate() {
        text.push_str(&format!("{:>3}. {}", index + 1, track.name));
        if !track.artists.is_empty() {
            text.push_str(&format!(" — {}", track.artists.join(", ")));
        }
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;
    use crate::tests::parse;
    use scaletta_core::Play;

    #[test]
    fn run_takes_a_dry_run_flag() {
        for (arguments, expected) in [
            (&["rediscover", "run"][..], false),
            (&["rediscover", "run", "--dry-run"][..], true),
        ] {
            let Command::Rediscover(RediscoverCommand::Run { dry_run }) =
                parse(arguments).unwrap().command
            else {
                panic!("parsed as a different command");
            };
            assert_eq!(dry_run, expected);
        }
    }

    #[test]
    fn track_list_numbers_the_tracks() {
        let tracks = [
            Track {
                uri: "a".to_string(),
                name: "Song".to_string(),
                artists: vec!["Ann".to_string(), "Bob".to_string()],
                isrc: None,
            },
            Track {
                uri: "b".to_string(),
                name: "Instrumental".to_string(),
                artists: vec![],
                isrc: None,
            },
        ];
        assert_eq!(
            track_list(&tracks),
            "  1. Song — Ann, Bob\n  2. Instrumental\n"
        );
    }

    #[test]
    fn history_is_used_only_when_there_is_one_and_it_is_wanted() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::in_dir(folder.path());

        // Nothing recorded yet: not used, and no empty file is left behind.
        assert_eq!(played_lately(&paths, 90).unwrap(), None);
        assert!(!paths.file(HISTORY_FILE).exists());

        // One play a moment ago, one long ago.
        let now = unix_now();
        let timestamp = |seconds_ago: u64| {
            let (year, month, day) = scaletta_core::civil_from_days(
                i64::try_from((now - seconds_ago) / 86_400).unwrap(),
            );
            format!("{year:04}-{month:02}-{day:02}T00:00:00Z")
        };
        let play = |seconds_ago: u64, uri: &str| Play {
            played_at: timestamp(seconds_ago),
            track: Track {
                uri: uri.to_string(),
                name: uri.to_string(),
                artists: vec![],
                isrc: None,
            },
            album: None,
            duration_ms: 1,
            context_uri: None,
        };
        let mut store = Store::open(&paths.file(HISTORY_FILE)).unwrap();
        store
            .record(&[play(2 * 86_400, "recent"), play(400 * 86_400, "old")])
            .unwrap();
        drop(store);

        let played = played_lately(&paths, 90).unwrap().unwrap();
        assert!(
            played.contains("recent") && !played.contains("old"),
            "{played:?}"
        );
        // Switched off in the settings.
        assert_eq!(played_lately(&paths, 0).unwrap(), None);
    }
}
