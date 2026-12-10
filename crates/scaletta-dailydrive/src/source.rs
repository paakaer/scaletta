use scaletta_core::{Episode, Result, Show, SpotifyClient, TimeRange, Track};

/// The lookups Daily Drive needs from Spotify.
///
/// A trait is a set of functions a type promises to provide, much like an
/// abstract base class made only of pure virtual functions. The planning
/// code is written against this trait rather than against `SpotifyClient`,
/// so the tests can hand it a stand-in that answers from memory. That checks
/// the planning without any HTTP at all.
pub trait Source {
    fn show(&mut self, show: &str, market: Option<&str>) -> Result<Show>;

    /// Episodes of a show, newest first, skipping the `offset` newest.
    fn show_episodes(
        &mut self,
        show: &Show,
        limit: u8,
        offset: usize,
        market: Option<&str>,
    ) -> Result<Vec<Episode>>;

    /// Whether `Episode::finished` can be trusted. Without a login that
    /// allows it, Spotify reports every episode as unfinished.
    fn knows_finished_episodes(&self) -> bool;

    /// The podcasts the logged-in user follows.
    fn followed_shows(&mut self) -> Result<Vec<Show>>;

    /// Podcasts whose name or description matches `query`.
    fn search_shows(&mut self, query: &str, limit: u8, market: Option<&str>) -> Result<Vec<Show>>;

    fn top_tracks(&mut self, range: TimeRange, count: usize) -> Result<Vec<Track>>;

    fn search_tracks(&mut self, query: &str, limit: u8, market: Option<&str>)
    -> Result<Vec<Track>>;

    fn playlist_tracks(&mut self, playlist: &str) -> Result<Vec<Track>>;
}

/// The real thing. `SpotifyClient` already has methods with these names, so
/// each function just passes the call along. Writing `SpotifyClient::show`
/// spells out that the client's own method is meant, not this trait's.
impl Source for SpotifyClient {
    fn show(&mut self, show: &str, market: Option<&str>) -> Result<Show> {
        SpotifyClient::show(self, show, market)
    }

    fn show_episodes(
        &mut self,
        show: &Show,
        limit: u8,
        offset: usize,
        market: Option<&str>,
    ) -> Result<Vec<Episode>> {
        SpotifyClient::show_episodes(self, show, limit, offset, market)
    }

    fn knows_finished_episodes(&self) -> bool {
        SpotifyClient::knows_finished_episodes(self)
    }

    fn followed_shows(&mut self) -> Result<Vec<Show>> {
        SpotifyClient::followed_shows(self)
    }

    fn search_shows(&mut self, query: &str, limit: u8, market: Option<&str>) -> Result<Vec<Show>> {
        SpotifyClient::search_shows(self, query, limit, market)
    }

    fn top_tracks(&mut self, range: TimeRange, count: usize) -> Result<Vec<Track>> {
        SpotifyClient::top_tracks(self, range, count)
    }

    fn search_tracks(
        &mut self,
        query: &str,
        limit: u8,
        market: Option<&str>,
    ) -> Result<Vec<Track>> {
        SpotifyClient::search_tracks(self, query, limit, market)
    }

    fn playlist_tracks(&mut self, playlist: &str) -> Result<Vec<Track>> {
        SpotifyClient::playlist_tracks(self, playlist)
    }
}
