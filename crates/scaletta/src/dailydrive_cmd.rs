use anyhow::Result;
use clap::{Args, Subcommand};
use scaletta_core::{Episode, Item, Track};
use scaletta_dailydrive::{MixPattern, mix};

#[derive(Debug, Subcommand)]
pub enum DailydriveCommand {
    /// Show how a mix pattern lays out a playlist, using placeholder items.
    Preview(PreviewArgs),
}

#[derive(Debug, Args)]
pub struct PreviewArgs {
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

pub fn run(command: DailydriveCommand) -> Result<()> {
    match command {
        DailydriveCommand::Preview(args) => print!("{}", preview(&args)),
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
