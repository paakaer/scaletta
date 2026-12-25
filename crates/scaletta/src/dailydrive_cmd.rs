use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use console::Color;
use scaletta_core::{Episode, Error, Item, Track, unix_now};
use scaletta_dailydrive::{
    DailyDriveConfig, MixPattern, Plan, Refresh, Rng, State, StateStore, mix, plan,
    refresh_podcasts,
};

use crate::{session, ui};

#[derive(Debug, Subcommand)]
pub enum DailydriveCommand {
    /// Build the playlist from your shows and music, and update it on Spotify.
    Run {
        /// Show what the playlist would contain, without changing it.
        #[arg(long)]
        dry_run: bool,

        /// Keep the songs of the last full run and only bring in newer
        /// episodes. Leaves the playlist alone when there are none.
        #[arg(long)]
        podcasts_only: bool,
    },

    /// Show how a mix pattern lays out a playlist, using placeholder items.
    Preview(PreviewArgs),
}

#[derive(Debug, Args)]
pub struct PreviewArgs {
    /// Order of podcast (P) and music (M) slots; repeats until items run out.
    #[arg(long, default_value_t)]
    pattern: MixPattern,

    /// Episodes pinned ahead of the others, in the first podcast slots.
    #[arg(long, default_value_t = 1)]
    pinned: u16,

    /// Episodes placed by the pattern.
    #[arg(long, default_value_t = 3)]
    episodes: u16,

    /// Songs placed by the pattern.
    #[arg(long, default_value_t = 19)]
    tracks: u16,
}

pub fn run(command: DailydriveCommand) -> Result<()> {
    match command {
        DailydriveCommand::Run {
            dry_run,
            podcasts_only,
        } => build_playlist(dry_run, podcasts_only)?,
        DailydriveCommand::Preview(args) => print!("{}", preview(&args)),
    }
    Ok(())
}

/// The file Daily Drive keeps its memory in, inside scaletta's folder.
const STATE_FILE: &str = "dailydrive-state.json";

/// Gathers episodes and songs, shows the result, and unless this is a dry
/// run replaces the playlist's contents with it.
///
/// With `podcasts_only`, the songs of the last full run are kept and only
/// newer episodes are brought in.
fn build_playlist(dry_run: bool, podcasts_only: bool) -> Result<()> {
    let (paths, config) = session::load_config()?;
    let settings = DailyDriveConfig::from_config(&config)?;
    let mut client = session::client(&config.spotify, &paths)?;
    // Changing a playlist needs the user. Find out now, not after the lookups.
    if !dry_run && !client.is_user() {
        return Err(Error::NotLoggedIn.into());
    }
    let market = config.spotify.market.as_deref();
    let store = StateStore::new(paths.file(STATE_FILE));

    // A podcast refresh builds on what an earlier full run left behind, and
    // the podcast rotation learns from it. A full run can do without it.
    let saved = if podcasts_only {
        store.load()?
    } else {
        store.load().unwrap_or_else(|error| {
            println!("{}", ui::note(&format!("{error}; starting afresh.")));
            None
        })
    };
    let previous = if podcasts_only { saved.clone() } else { None };
    if podcasts_only && previous.is_none() {
        println!(
            "{}",
            ui::note("No full run has been recorded yet, so this run chooses the songs too.")
        );
    }

    let waiting = ui::spinner("Asking Spotify for episodes and songs...");
    // A full run is treated as a refresh that found everything new, so both
    // kinds of run come out of this `match` as the same type.
    let outcome = match &previous {
        Some(previous) => refresh_podcasts(&mut client, &settings, market, previous),
        None => plan(
            &mut client,
            &settings,
            market,
            &mut Rng::new(),
            saved.as_ref(),
            unix_now(),
        )
        .map(Refresh::Changed),
    };
    // Cleared before `?` can return, so an error is not printed beside it.
    waiting.finish_and_clear();

    let plan = match outcome? {
        Refresh::Changed(plan) => plan,
        Refresh::Unchanged { notes } => {
            for note in &notes {
                println!("{}", ui::note(note));
            }
            println!("No newer episodes. The playlist was left as it is.");
            return Ok(());
        }
    };
    print!("{}", report(&plan));

    if dry_run {
        println!("{}", ui::dry_run("the playlist was not changed."));
        return Ok(());
    }
    ui::while_waiting("Updating the playlist on Spotify...", || {
        client.replace_playlist_items(&settings.playlist, &plan.uris())
    })?;
    println!(
        "{}",
        ui::success(&format!(
            "The playlist on Spotify now has these {} items.",
            plan.items.len()
        ))
    );

    let now = unix_now();
    if settings.describe {
        let description = plan.description(previous.is_some(), now);
        // The playlist itself is already updated, so a failure here is
        // reported and the run carries on.
        if let Err(error) = client.set_playlist_description(&settings.playlist, &description) {
            println!(
                "{}",
                ui::note(&format!(
                    "the playlist was updated, but its description could not be changed: {error}"
                ))
            );
        }
    }
    let state = match &previous {
        Some(previous) => State::after_refresh(&plan, previous, now),
        None => State::after_full_run(&plan, now),
    };
    store.save(&state).context(
        "the playlist was updated, but it could not be recorded for the next podcast refresh",
    )?;
    Ok(())
}

/// The planned playlist as text: the items, a count, and any notes.
fn report(plan: &Plan) -> String {
    let mut text = listing(&plan.items);
    text.push_str(&format!(
        "\n{}\n",
        ui::dim(format!(
            "{} episodes and {} songs.",
            plan.episode_count(),
            plan.track_count()
        ))
    ));
    if !plan.length_report.is_empty() {
        text.push_str(&format!("\n{}\n", ui::dim("Playlist length:")));
        for line in &plan.length_report {
            text.push_str(&format!("{}\n", ui::dim(format!("  {line}"))));
        }
    }
    if !plan.rotation_report.is_empty() {
        text.push_str(&format!("\n{}\n", ui::dim("Podcast rotation:")));
        for line in &plan.rotation_report {
            text.push_str(&format!("{}\n", ui::dim(format!("  {line}"))));
        }
    }
    for note in &plan.notes {
        text.push_str(&format!("{}\n", ui::note(note)));
    }
    text
}

/// One numbered line per item, saying whether it is a podcast or music.
fn listing(items: &[Item]) -> String {
    let mut text = String::new();
    for (index, item) in items.iter().enumerate() {
        let kind = match item {
            Item::Episode(_) => ui::label("podcast", 8, Color::Magenta),
            Item::Track(_) => ui::label("music", 8, Color::Green),
        };
        let number = ui::dim(format!("{:>3}.", index + 1));
        text.push_str(&format!("{number} {kind} {item}\n"));
    }
    text
}

/// Lays out placeholder items with the real mixing logic and returns the
/// listing as text.
fn preview(args: &PreviewArgs) -> String {
    let pinned = (1..=args.pinned)
        .map(|n| placeholder_episode(format!("Pinned show {n}")))
        .collect();
    let episodes = (1..=args.episodes)
        .map(|n| placeholder_episode(format!("Show {n}")))
        .collect();
    let tracks = (1..=args.tracks)
        .map(|n| Track {
            uri: format!("spotify:track:placeholder{n}"),
            name: format!("Song {n}"),
            artists: vec!["Artist".to_string()],
            isrc: None,
        })
        .collect();

    let playlist = mix(pinned, episodes, tracks, &args.pattern);

    format!(
        "Pattern {}: {} items\n{}",
        args.pattern,
        playlist.len(),
        listing(&playlist)
    )
}

fn placeholder_episode(show: String) -> Episode {
    Episode {
        uri: format!("spotify:episode:{}", show.to_lowercase().replace(' ', "-")),
        name: "Latest episode".to_string(),
        show,
        ..Episode::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;
    use crate::tests::parse;

    #[test]
    fn preview_lists_items_in_mixed_order() {
        let cli = parse(&[
            "dailydrive",
            "preview",
            "--pattern",
            "pm",
            "--pinned",
            "1",
            "--episodes",
            "1",
            "--tracks",
            "2",
        ])
        .unwrap();
        let Command::Dailydrive(DailydriveCommand::Preview(args)) = cli.command else {
            panic!("parsed as a different command");
        };

        assert_eq!(
            preview(&args),
            "Pattern PM: 4 items\n\
             \x20 1. podcast  [Pinned show 1] Latest episode\n\
             \x20 2. music    Song 1 — Artist\n\
             \x20 3. podcast  [Show 1] Latest episode\n\
             \x20 4. music    Song 2 — Artist\n"
        );
    }

    #[test]
    fn run_changes_the_playlist_unless_told_not_to() {
        for (arguments, expected) in [
            (&["dailydrive", "run"][..], (false, false)),
            (&["dailydrive", "run", "--dry-run"][..], (true, false)),
            (&["dailydrive", "run", "--podcasts-only"][..], (false, true)),
            (
                &["dailydrive", "run", "--podcasts-only", "--dry-run"][..],
                (true, true),
            ),
        ] {
            let Command::Dailydrive(DailydriveCommand::Run {
                dry_run,
                podcasts_only,
            }) = parse(arguments).unwrap().command
            else {
                panic!("parsed as a different command");
            };
            assert_eq!((dry_run, podcasts_only), expected);
        }
    }

    #[test]
    fn report_lists_the_items_then_counts_and_notes() {
        let plan = Plan {
            items: vec![
                Item::Episode(placeholder_episode("News".to_string())),
                Item::Track(Track {
                    uri: "spotify:track:1".to_string(),
                    name: "Song".to_string(),
                    artists: vec!["Artist".to_string()],
                    isrc: None,
                }),
            ],
            notes: vec!["Found only 1 of the 19 songs asked for.".to_string()],
            rotation: None,
            rotation_report: vec!["News (tier A, 90% heard): added.".to_string()],
            uses: vec![],
            length_factor: 1.0,
            length_report: vec!["Last drive: you got to item 2 of 2.".to_string()],
            recent_songs: vec![],
        };

        assert_eq!(
            report(&plan),
            "\x20 1. podcast  [News] Latest episode\n\
             \x20 2. music    Song — Artist\n\
             \n\
             1 episodes and 1 songs.\n\
             \n\
             Playlist length:\n\
             \x20 Last drive: you got to item 2 of 2.\n\
             \n\
             Podcast rotation:\n\
             \x20 News (tier A, 90% heard): added.\n\
             Note: Found only 1 of the 19 songs asked for.\n"
        );
    }

    #[test]
    fn invalid_pattern_is_rejected_with_the_reason() {
        let error = parse(&["dailydrive", "preview", "--pattern", "PXM"]).unwrap_err();
        assert!(
            error.to_string().contains("only P and M are allowed"),
            "{error}"
        );
    }
}
