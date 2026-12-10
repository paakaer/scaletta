use anyhow::Result;
use clap::Subcommand;
use scaletta_core::{Item, Show, TimeRange, parse_market};

use crate::{session, ui};

#[derive(Debug, Subcommand)]
pub enum SpotifyCommand {
    /// List the newest episodes of a podcast.
    Episodes {
        /// The podcast: its ID, share link or URI.
        show: String,

        /// How many episodes to list (Spotify allows up to 50).
        #[arg(long, default_value_t = 3)]
        limit: u8,

        /// Two-letter country code, for example IT. Defaults to the one in config.toml.
        #[arg(long, value_parser = market_argument)]
        market: Option<String>,
    },

    /// Find a podcast by name, to get its ID or link.
    Shows {
        /// The name, or part of it.
        query: String,

        /// How many shows to list (Spotify allows up to 10).
        #[arg(long, default_value_t = 5)]
        limit: u8,

        /// Two-letter country code, for example IT. Defaults to the one in config.toml.
        #[arg(long, value_parser = market_argument)]
        market: Option<String>,
    },

    /// Search for tracks, for example: scaletta spotify search 'genre:"indie pop"'
    Search {
        /// What to look for, in Spotify's search syntax.
        query: String,

        /// How many tracks to list (Spotify allows up to 10).
        #[arg(long, default_value_t = 10)]
        limit: u8,

        /// Two-letter country code, for example IT. Defaults to the one in config.toml.
        #[arg(long, value_parser = market_argument)]
        market: Option<String>,
    },

    /// List the tracks you play most. Needs a login.
    TopTracks {
        /// How far back to look: short (4 weeks), medium (6 months) or long (a year).
        #[arg(long, default_value_t)]
        range: TimeRange,

        /// How many tracks to list.
        #[arg(long, default_value_t = 20)]
        count: usize,
    },

    /// List the songs in a playlist.
    Playlist {
        /// The playlist: its ID, share link or URI.
        playlist: String,
    },
}

pub fn run(command: SpotifyCommand) -> Result<()> {
    let (paths, config) = session::load_config()?;
    let mut client = session::client(&config.spotify, &paths)?;

    // `--market` wins over the configuration file.
    let market = |flag: Option<String>| flag.or_else(|| config.spotify.market.clone());

    let waiting = ui::spinner("Asking Spotify...");
    let items: Vec<Item> = match command {
        SpotifyCommand::Episodes {
            show,
            limit,
            market: flag,
        } => {
            let market = market(flag);
            let show = client.show(&show, market.as_deref())?;
            let episodes = client.show_episodes(&show, limit, 0, market.as_deref())?;
            episodes.into_iter().map(Item::from).collect()
        }
        SpotifyCommand::Shows {
            query,
            limit,
            market: flag,
        } => {
            let market = market(flag);
            let shows = client.search_shows(&query, limit, market.as_deref())?;
            waiting.finish_and_clear();
            // Shows are not playlist items, so they have their own listing.
            print!("{}", show_listing(&shows));
            return Ok(());
        }
        SpotifyCommand::Search {
            query,
            limit,
            market: flag,
        } => {
            let market = market(flag);
            let tracks = client.search_tracks(&query, limit, market.as_deref())?;
            tracks.into_iter().map(Item::from).collect()
        }
        SpotifyCommand::TopTracks { range, count } => {
            let tracks = client.top_tracks(range, count)?;
            tracks.into_iter().map(Item::from).collect()
        }
        SpotifyCommand::Playlist { playlist } => {
            let tracks = client.playlist_tracks(&playlist)?;
            tracks.into_iter().map(Item::from).collect()
        }
    };

    waiting.finish_and_clear();
    print!("{}", listing(&items));
    Ok(())
}

/// Checks `--market` while the command line is read, so a typo is reported
/// like any other bad argument.
fn market_argument(text: &str) -> Result<String, String> {
    parse_market(text).map_err(|error| error.to_string())
}

/// One numbered entry per show, with the link to paste into config.toml.
pub fn show_listing(shows: &[Show]) -> String {
    if shows.is_empty() {
        return "Nothing found.\n".to_string();
    }
    let mut text = String::new();
    for (index, show) in shows.iter().enumerate() {
        text.push_str(&format!(
            "{} {}\n     {}\n",
            ui::dim(format!("{:>3}.", index + 1)),
            show.name,
            ui::link(format!("https://open.spotify.com/show/{}", show.id))
        ));
    }
    text
}

fn listing(items: &[Item]) -> String {
    if items.is_empty() {
        return "Nothing found.\n".to_string();
    }
    let mut text = String::new();
    for (index, item) in items.iter().enumerate() {
        text.push_str(&format!(
            "{} {item}\n     {}\n",
            ui::dim(format!("{:>3}.", index + 1)),
            ui::dim(item.uri())
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;
    use crate::tests::parse;
    use scaletta_core::Track;

    #[test]
    fn listing_shows_each_item_with_its_uri() {
        let items = [Item::Track(Track {
            uri: "spotify:track:1".to_string(),
            name: "Song".to_string(),
            artists: vec!["Artist".to_string()],
            isrc: None,
        })];
        assert_eq!(
            listing(&items),
            "  1. Song — Artist\n     spotify:track:1\n"
        );
        assert_eq!(listing(&[]), "Nothing found.\n");
    }

    #[test]
    fn show_listing_gives_each_show_with_its_link() {
        let shows = [Show {
            id: "6z4NLXyHPga1UmSJsPK7G1".to_string(),
            name: "Freakonomics Radio".to_string(),
            ..Show::default()
        }];
        assert_eq!(
            show_listing(&shows),
            "  1. Freakonomics Radio\n     https://open.spotify.com/show/6z4NLXyHPga1UmSJsPK7G1\n"
        );
        assert_eq!(show_listing(&[]), "Nothing found.\n");
    }

    #[test]
    fn top_tracks_reads_the_time_range() {
        let cli = parse(&["spotify", "top-tracks", "--range", "long", "--count", "5"]).unwrap();
        let Command::Spotify(SpotifyCommand::TopTracks { range, count }) = cli.command else {
            panic!("parsed as a different command");
        };
        assert_eq!(range, TimeRange::Long);
        assert_eq!(count, 5);

        let error = parse(&["spotify", "top-tracks", "--range", "forever"]).unwrap_err();
        assert!(error.to_string().contains("short, medium, long"), "{error}");
    }

    #[test]
    fn market_is_checked_and_upper_cased_on_the_command_line() {
        let cli = parse(&["spotify", "search", "x", "--market", "it"]).unwrap();
        let Command::Spotify(SpotifyCommand::Search { market, .. }) = cli.command else {
            panic!("parsed as a different command");
        };
        assert_eq!(market.as_deref(), Some("IT"));

        let error = parse(&["spotify", "search", "x", "--market", "Italy"]).unwrap_err();
        assert!(
            error.to_string().contains("two-letter country code"),
            "{error}"
        );
    }
}
