use scaletta_core::{
    EPISODES_LIMIT_MAX, Episode, Play, Result, Show, SpotifyClient, TimeRange, Track,
};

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

    /// Whether the login includes the permission `scope` (such as
    /// `user-library-read`). Daily Drive checks before a lookup it can do
    /// without, and leaves that part out with a note instead of failing.
    /// Stand-ins in tests have every permission unless they say otherwise.
    fn has_permission(&self, _scope: &str) -> bool {
        true
    }

    /// One episode, with how far the user got in it.
    fn episode(&mut self, episode: &str, market: Option<&str>) -> Result<Episode>;

    /// The tracks the user played last, newest first, with what each was
    /// played from.
    fn recently_played(&mut self) -> Result<Vec<Play>>;

    /// The podcasts the logged-in user follows.
    fn followed_shows(&mut self) -> Result<Vec<Show>>;

    /// Podcasts whose name or description matches `query`.
    fn search_shows(&mut self, query: &str, limit: u8, market: Option<&str>) -> Result<Vec<Show>>;

    fn top_tracks(&mut self, range: TimeRange, count: usize) -> Result<Vec<Track>>;

    fn search_tracks(&mut self, query: &str, limit: u8, market: Option<&str>)
    -> Result<Vec<Track>>;

    fn playlist_tracks(&mut self, playlist: &str) -> Result<Vec<Track>>;
}

/// How many episodes more than wanted are asked for, see [`newest_episodes`].
const HIDDEN_ALLOWANCE: u8 = 5;

/// The `count` newest episodes of a show that Spotify lets apps play.
///
/// Spotify sometimes puts `null` in a show's list where an episode is not
/// available to apps, even at the top: asking The Essential for its newest
/// episode got `[null]` while the app showed today's. So a few more are
/// asked for and the first `count` that are there are kept.
pub(crate) fn newest_episodes(
    source: &mut impl Source,
    show: &Show,
    count: u8,
    market: Option<&str>,
) -> Result<Vec<Episode>> {
    let ask = count
        .saturating_add(HIDDEN_ALLOWANCE)
        .min(EPISODES_LIMIT_MAX);
    let mut episodes = source.show_episodes(show, ask, 0, market)?;
    episodes.truncate(usize::from(count));
    Ok(episodes)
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

    fn has_permission(&self, scope: &str) -> bool {
        SpotifyClient::has_permission(self, scope)
    }

    fn episode(&mut self, episode: &str, market: Option<&str>) -> Result<Episode> {
        SpotifyClient::episode(self, episode, market)
    }

    fn recently_played(&mut self) -> Result<Vec<Play>> {
        SpotifyClient::recently_played(self, scaletta_core::RECENTLY_PLAYED_MAX)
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
