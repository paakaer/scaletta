use anyhow::Result;
use clap::Subcommand;
use scaletta_core::{
    Authenticator, Config, Error, Item, Paths, SpotifyClient, TimeRange, TokenStore, parse_market,
};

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
    let paths = Paths::locate()?;
    let config = Config::load(&paths)?;
    let mut client = client(&config, &paths)?;

    // `--market` wins over the configuration file.
    let market = |flag: Option<String>| flag.or_else(|| config.spotify.market.clone());

    let items: Vec<Item> = match command {
        SpotifyCommand::Episodes {
            show,
            limit,
            market: flag,
        } => {
            let market = market(flag);
            let show = client.show(&show, market.as_deref())?;
            let episodes = client.show_episodes(&show, limit, market.as_deref())?;
            episodes.into_iter().map(Item::from).collect()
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

    print!("{}", listing(&items));
    Ok(())
}

/// Checks `--market` while the command line is read, so a typo is reported
/// like any other bad argument.
fn market_argument(text: &str) -> Result<String, String> {
    parse_market(text).map_err(|error| error.to_string())
}

/// A client for the logged-in user, or for the app alone when nobody is
/// logged in. The app alone is enough for everything except top tracks.
fn client(config: &Config, paths: &Paths) -> Result<SpotifyClient> {
    let auth = Authenticator::new(&config.spotify);
    let store = TokenStore::new(paths.token_file());
    match SpotifyClient::for_user(auth.clone(), store) {
        Ok(client) => Ok(client),
        Err(Error::NotLoggedIn) => Ok(SpotifyClient::for_app(auth)),
        Err(error) => Err(error.into()),
    }
}

fn listing(items: &[Item]) -> String {
    if items.is_empty() {
        return "Nothing found.\n".to_string();
    }
    let mut text = String::new();
    for (index, item) in items.iter().enumerate() {
        text.push_str(&format!("{:>3}. {item}\n     {}\n", index + 1, item.uri()));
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
        })];
        assert_eq!(
            listing(&items),
            "  1. Song — Artist\n     spotify:track:1\n"
        );
        assert_eq!(listing(&[]), "Nothing found.\n");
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
