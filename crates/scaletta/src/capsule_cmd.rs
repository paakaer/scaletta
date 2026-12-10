use anyhow::{Result, bail};
use clap::Subcommand;
use scaletta_core::{Error, TimeRange, YearMonth, unix_now};
use scaletta_playlists::capsule::{CapsuleConfig, CapsuleStore};

use crate::rediscover_cmd::track_list;
use crate::{session, ui};

/// The file that records which playlist holds which month's capsule.
const CAPSULES_FILE: &str = "capsules.json";

#[derive(Debug, Subcommand)]
pub enum CapsuleCommand {
    /// Save the tracks you played most over the last four weeks to a
    /// playlist named after the month. Meant to run on the 1st.
    Run {
        /// Show what would be saved, without creating or changing anything.
        #[arg(long)]
        dry_run: bool,

        /// The month to name the playlist after, like 2026-11. Without it,
        /// the month before the current one. This changes only the name:
        /// the tracks are always those of the last four weeks.
        #[arg(long, value_name = "YYYY-MM")]
        month: Option<YearMonth>,
    },
}

pub fn run(command: CapsuleCommand) -> Result<()> {
    let CapsuleCommand::Run { dry_run, month } = command;

    let (paths, config) = session::load_config()?;
    let settings = CapsuleConfig::from_config(&config)?;
    let mut client = session::client(&config.spotify, &paths)?;
    // Top tracks are personal, so even a dry run needs the login.
    if !client.is_user() {
        return Err(Error::NotLoggedIn.into());
    }

    let month = month.unwrap_or_else(|| default_month(unix_now()));
    let name = settings.playlist_name(month);

    let tracks = ui::while_waiting("Asking Spotify for your top tracks...", || {
        client.top_tracks(TimeRange::Short, settings.songs)
    })?;
    if tracks.is_empty() {
        bail!("Spotify returned no top tracks, so there is nothing to save");
    }
    println!("{}", ui::heading(&name));
    print!("{}", track_list(&tracks));

    let store = CapsuleStore::new(paths.file(CAPSULES_FILE));
    let mut capsules = store.load()?;
    let existing = capsules.playlist_for(month).map(str::to_string);

    if dry_run {
        match existing {
            Some(_) => println!(
                "{}",
                ui::dry_run(&format!("the capsule for {month} would be updated."))
            ),
            None => println!(
                "{}",
                ui::dry_run(&format!("a playlist named \"{name}\" would be created."))
            ),
        }
        return Ok(());
    }

    let playlist_id = match existing {
        Some(id) => id,
        None => {
            let description = format!("The tracks played most around {month}. Saved by scaletta.");
            let created = ui::while_waiting("Creating the playlist...", || {
                client.create_playlist(&name, &description, settings.public)
            })?;
            // Recorded before the tracks go in: if filling it fails, the
            // next run finishes this playlist instead of making another.
            capsules.remember(month, created.id.clone());
            store.save(&capsules)?;
            created.id
        }
    };

    let uris: Vec<String> = tracks.into_iter().map(|track| track.uri).collect();
    ui::while_waiting("Saving the songs...", || {
        client.replace_playlist_items(&playlist_id, &uris)
    })?;
    println!(
        "{}",
        ui::success(&format!(
            "Saved {} songs to the playlist \"{name}\".",
            uris.len()
        ))
    );
    Ok(())
}

/// The month a capsule is named after when none is given: the one before
/// the current month, because the run on the 1st looks back.
fn default_month(now_secs: u64) -> YearMonth {
    YearMonth::containing(now_secs).previous()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;
    use crate::tests::parse;

    #[test]
    fn the_capsule_is_named_after_last_month_by_default() {
        // 1,796,756,651 seconds after 1970 is 8 December 2026.
        assert_eq!(default_month(1_796_756_651).to_string(), "2026-11");
        // In January it reaches back into the previous year.
        let january_2027 = 1_796_756_651 + 40 * 86_400;
        assert_eq!(default_month(january_2027).to_string(), "2026-12");
    }

    #[test]
    fn run_reads_its_options() {
        let cli = parse(&["capsule", "run", "--dry-run", "--month", "2026-05"]).unwrap();
        let Command::Capsule(CapsuleCommand::Run { dry_run, month }) = cli.command else {
            panic!("parsed as a different command");
        };
        assert!(dry_run);
        assert_eq!(month.unwrap().to_string(), "2026-05");

        let cli = parse(&["capsule", "run"]).unwrap();
        let Command::Capsule(CapsuleCommand::Run { dry_run, month }) = cli.command else {
            panic!("parsed as a different command");
        };
        assert!(!dry_run);
        assert_eq!(month, None);
    }

    #[test]
    fn a_badly_written_month_is_explained() {
        let error = parse(&["capsule", "run", "--month", "May"]).unwrap_err();
        assert!(error.to_string().contains("for example 2026-12"), "{error}");
    }
}
