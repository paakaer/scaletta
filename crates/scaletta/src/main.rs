//! The `scaletta` command-line program.
//!
//! This file only reads the command line and prints results. The actual work
//! lives in the library crates, where it can be tested without a terminal.

use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use scaletta_core::{Episode, Item, Track};
use scaletta_dailydrive::{MixPattern, mix};

/// A companion toolkit for Spotify.
#[derive(Debug, Parser)]
#[command(name = "scaletta", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

/// One entry per feature.
#[derive(Debug, Subcommand)]
enum Command {
    /// A playlist that mixes podcast episodes with music.
    #[command(subcommand)]
    Dailydrive(DailydriveCommand),
}

#[derive(Debug, Subcommand)]
enum DailydriveCommand {
    /// Show how a mix pattern lays out a playlist, using placeholder items.
    Preview(PreviewArgs),
}

#[derive(Debug, Args)]
struct PreviewArgs {
    /// Order of podcast (P) and music (M) slots; repeats until items run out.
    #[arg(long, default_value_t)]
    pattern: MixPattern,

    /// Episodes pinned to the top, before the pattern starts.
    #[arg(long, default_value_t = 1)]
    pinned: u16,

    /// Episodes placed by the pattern.
    #[arg(long, default_value_t = 3)]
    episodes: u16,

    /// Songs placed by the pattern.
    #[arg(long, default_value_t = 19)]
    tracks: u16,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Dailydrive(DailydriveCommand::Preview(args)) => print!("{}", preview(&args)),
    }
    Ok(())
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
        })
        .collect();

    let playlist = mix(pinned, episodes, tracks, &args.pattern);

    let mut listing = format!("Pattern {}: {} items\n", args.pattern, playlist.len());
    for (index, item) in playlist.iter().enumerate() {
        let kind = match item {
            Item::Episode(_) => "podcast",
            Item::Track(_) => "music",
        };
        listing.push_str(&format!("{:>3}. {kind:<8} {item}\n", index + 1));
    }
    listing
}

fn placeholder_episode(show: String) -> Episode {
    Episode {
        uri: format!("spotify:episode:{}", show.to_lowercase().replace(' ', "-")),
        name: "Latest episode".to_string(),
        show,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(arguments: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(["scaletta"].iter().chain(arguments))
    }

    #[test]
    fn command_line_definition_is_consistent() {
        Cli::command().debug_assert();
    }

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
        let Command::Dailydrive(DailydriveCommand::Preview(args)) = cli.command;

        assert_eq!(
            preview(&args),
            "Pattern PM: 4 items\n\
             \x20 1. podcast  [Pinned show 1] Latest episode\n\
             \x20 2. podcast  [Show 1] Latest episode\n\
             \x20 3. music    Song 1 — Artist\n\
             \x20 4. music    Song 2 — Artist\n"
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
