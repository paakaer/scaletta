use std::thread::sleep;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use ureq::Body;
use ureq::http::Response;

use crate::auth::{Authenticator, SCOPE_LIBRARY, SCOPE_PLAYBACK_POSITION, SCOPE_RECENTLY_PLAYED};
use crate::error::{Error, Result};
use crate::id::spotify_id;
use crate::model::{Episode, Play, Playlist, Show, TimeRange, Track};
use crate::time::parse_date_days;
use crate::token::{AppToken, TokenStore, UserToken, unix_now};

/// Spotify's Web API.
pub const API_URL: &str = "https://api.spotify.com/v1";

/// The most results Spotify returns for one search.
pub const SEARCH_LIMIT_MAX: u8 = 10;
/// The most episodes Spotify returns for one request.
pub const EPISODES_LIMIT_MAX: u8 = 50;
/// The most items one playlist request can read or write.
const PLAYLIST_PAGE: usize = 100;
/// The most tracks one top-tracks request returns.
const TOP_TRACKS_PAGE: usize = 50;
/// The most recent plays Spotify returns. It keeps no more than these.
pub const RECENTLY_PLAYED_MAX: u8 = 50;
/// The most followed podcasts one request returns.
const FOLLOWED_SHOWS_PAGE: usize = 50;

/// How often a request is repeated after Spotify says "slow down", and the
/// longest pause it is willing to sit through each time.
const RATE_LIMIT_RETRIES: u32 = 3;
const RATE_LIMIT_MAX_WAIT_SECS: u64 = 30;

/// Makes requests to the Spotify Web API.
///
/// Methods take `&mut self` because any request may have to renew the access
/// token first, which changes the client's state.
pub struct SpotifyClient {
    agent: ureq::Agent,
    api_url: String,
    auth: Authenticator,
    session: Session,
}

/// Whose name the requests are made in.
enum Session {
    /// A logged-in user. The store is where renewed tokens are saved.
    User { token: UserToken, store: TokenStore },
    /// The app itself: public catalogue only. The token is fetched on first use.
    App { token: Option<AppToken> },
}

#[derive(Clone, Copy)]
enum Method {
    Get,
    Put,
    Post,
}

impl SpotifyClient {
    /// A client for the user whose login is in `store`.
    pub fn for_user(auth: Authenticator, store: TokenStore) -> Result<Self> {
        let token = store.load()?.ok_or(Error::NotLoggedIn)?;
        Ok(SpotifyClient::new(auth, Session::User { token, store }))
    }

    /// A client that needs no login. It can look up shows, search and read
    /// public playlists, but cannot see or change anything personal.
    pub fn for_app(auth: Authenticator) -> Self {
        SpotifyClient::new(auth, Session::App { token: None })
    }

    fn new(auth: Authenticator, session: Session) -> Self {
        SpotifyClient {
            agent: auth.agent().clone(),
            api_url: API_URL.to_string(),
            auth,
            session,
        }
    }

    /// Points at a different API server. Tests use this to stand in a local
    /// fake for Spotify.
    pub fn with_api_url(mut self, url: impl Into<String>) -> Self {
        self.api_url = url.into();
        self
    }

    /// Whether requests are made for a logged-in user.
    pub fn is_user(&self) -> bool {
        matches!(self.session, Session::User { .. })
    }

    /// Looks up a podcast. `show` may be an ID, a share link or a URI.
    pub fn show(&mut self, show: &str, market: Option<&str>) -> Result<Show> {
        let id = spotify_id(show, "show")?;
        let found: ApiShow = self.get(&format!("/shows/{id}"), &market_query(market))?;
        Ok(found.into())
    }

    /// Episodes of a podcast, newest first. `offset` skips that many of the
    /// newest, which is how a caller pages back through a show.
    ///
    /// `limit` is cut down to what Spotify allows ([`EPISODES_LIMIT_MAX`]).
    pub fn show_episodes(
        &mut self,
        show: &Show,
        limit: u8,
        offset: usize,
        market: Option<&str>,
    ) -> Result<Vec<Episode>> {
        let id = spotify_id(&show.id, "show")?;
        let mut query = market_query(market);
        query.push(("limit", limit.clamp(1, EPISODES_LIMIT_MAX).to_string()));
        query.push(("offset", offset.to_string()));

        let page: Page<ApiEpisode> = self.get(&format!("/shows/{id}/episodes"), &query)?;
        Ok(page
            .items
            .into_iter()
            .flatten()
            .map(|episode| episode.into_episode(&show.name))
            .collect())
    }

    /// One episode, with how far the user got in it. `episode` may be an
    /// ID, a share link or a URI.
    pub fn episode(&mut self, episode: &str, market: Option<&str>) -> Result<Episode> {
        let id = spotify_id(episode, "episode")?;
        let found: ApiEpisode = self.get(&format!("/episodes/{id}"), &market_query(market))?;
        let show = found
            .show
            .as_ref()
            .map(|show| show.name.clone())
            .unwrap_or_default();
        Ok(found.into_episode(&show))
    }

    /// Whether Spotify will say which episodes this client's user has
    /// finished: there has to be a logged-in user, and the login has to
    /// include the playback position permission.
    pub fn knows_finished_episodes(&self) -> bool {
        match &self.session {
            Session::User { token, .. } => token
                .scopes
                .iter()
                .any(|held| held == SCOPE_PLAYBACK_POSITION),
            Session::App { .. } => false,
        }
    }

    /// Searches for podcasts by name. Returns up to `limit` shows, at most
    /// [`SEARCH_LIMIT_MAX`].
    pub fn search_shows(
        &mut self,
        query: &str,
        limit: u8,
        market: Option<&str>,
    ) -> Result<Vec<Show>> {
        let mut parameters = market_query(market);
        parameters.push(("q", query.to_string()));
        parameters.push(("type", "show".to_string()));
        parameters.push(("limit", limit.clamp(1, SEARCH_LIMIT_MAX).to_string()));

        let found: ShowSearchResponse = self.get("/search", &parameters)?;
        Ok(found
            .shows
            .items
            .into_iter()
            .flatten()
            .map(Show::from)
            .collect())
    }

    /// All the podcasts the logged-in user follows, in the order Spotify
    /// lists them.
    ///
    /// Spotify's API calls these "saved shows". Following a podcast in the
    /// app is what saves it, though the reference does not spell that out.
    pub fn followed_shows(&mut self) -> Result<Vec<Show>> {
        self.require_user()?;
        self.require_scope(SCOPE_LIBRARY)?;

        let mut shows = Vec::new();
        let mut offset = 0;
        loop {
            let page: Page<SavedShow> = self.get(
                "/me/shows",
                &[
                    ("limit", FOLLOWED_SHOWS_PAGE.to_string()),
                    ("offset", offset.to_string()),
                ],
            )?;
            offset += page.items.len();
            let last_page = page.next.is_none() || page.items.is_empty();
            shows.extend(
                page.items
                    .into_iter()
                    .flatten()
                    .filter_map(|saved| saved.show)
                    .map(Show::from),
            );
            if last_page {
                return Ok(shows);
            }
        }
    }

    /// The tracks the logged-in user plays most, up to `count` of them.
    pub fn top_tracks(&mut self, range: TimeRange, count: usize) -> Result<Vec<Track>> {
        self.require_user()?;

        let mut tracks = Vec::new();
        let mut offset = 0;
        while offset < count {
            let limit = (count - offset).min(TOP_TRACKS_PAGE);
            let page: Page<ApiTrack> = self.get(
                "/me/top/tracks",
                &[
                    ("time_range", range.as_api_str().to_string()),
                    ("limit", limit.to_string()),
                    ("offset", offset.to_string()),
                ],
            )?;
            let received = page.items.len();
            tracks.extend(
                page.items
                    .into_iter()
                    .flatten()
                    .filter_map(ApiTrack::into_track),
            );
            if received < limit {
                break; // Spotify has no more.
            }
            offset += received;
        }
        Ok(tracks)
    }

    /// The tracks the logged-in user played last, newest first.
    ///
    /// Spotify remembers only the last [`RECENTLY_PLAYED_MAX`] plays, and
    /// only music: podcast episodes are not included.
    pub fn recently_played(&mut self, limit: u8) -> Result<Vec<Play>> {
        self.require_user()?;
        self.require_scope(SCOPE_RECENTLY_PLAYED)?;

        let page: Page<ApiPlay> = self.get(
            "/me/player/recently-played",
            &[("limit", limit.clamp(1, RECENTLY_PLAYED_MAX).to_string())],
        )?;
        Ok(page
            .items
            .into_iter()
            .flatten()
            .filter_map(ApiPlay::into_play)
            .collect())
    }

    /// Searches for tracks. `query` uses Spotify's search syntax, for example
    /// `genre:"indie pop"`.
    ///
    /// `limit` is cut down to what Spotify allows ([`SEARCH_LIMIT_MAX`]).
    pub fn search_tracks(
        &mut self,
        query: &str,
        limit: u8,
        market: Option<&str>,
    ) -> Result<Vec<Track>> {
        let mut parameters = market_query(market);
        parameters.push(("q", query.to_string()));
        parameters.push(("type", "track".to_string()));
        parameters.push(("limit", limit.clamp(1, SEARCH_LIMIT_MAX).to_string()));

        let found: SearchResponse = self.get("/search", &parameters)?;
        Ok(found
            .tracks
            .items
            .into_iter()
            .flatten()
            .filter_map(ApiTrack::into_track)
            .collect())
    }

    /// All the songs in a playlist, in playlist order. Podcast episodes and
    /// files stored only on the user's own device are left out.
    pub fn playlist_tracks(&mut self, playlist: &str) -> Result<Vec<Track>> {
        let id = spotify_id(playlist, "playlist")?;
        let path = format!("/playlists/{id}/items");

        let mut tracks = Vec::new();
        let mut offset = 0;
        loop {
            let page: Page<PlaylistEntry> = self.get(
                &path,
                &[
                    ("limit", PLAYLIST_PAGE.to_string()),
                    ("offset", offset.to_string()),
                    // Ask only for what is used; a full page is about 20 times larger.
                    ("fields", PLAYLIST_FIELDS.to_string()),
                ],
            )?;
            offset += page.items.len();
            let last_page = page.next.is_none() || page.items.is_empty();
            tracks.extend(
                page.items
                    .into_iter()
                    .flatten()
                    .filter_map(|entry| entry.item)
                    .filter(|item| item.kind == "track" && !item.is_local)
                    .filter_map(ApiTrack::into_track),
            );
            if last_page {
                return Ok(tracks);
            }
        }
    }

    /// Makes the playlist contain exactly `uris`, in that order. Both track
    /// and episode URIs are accepted.
    ///
    /// Spotify takes 100 items per request. With more than that, the first
    /// request replaces the contents and the rest are appended, so a failure
    /// halfway leaves the playlist with only the first part.
    pub fn replace_playlist_items(&mut self, playlist: &str, uris: &[String]) -> Result<()> {
        self.require_user()?;
        let id = spotify_id(playlist, "playlist")?;
        let path = format!("/playlists/{id}/items");

        let mut chunks = uris.chunks(PLAYLIST_PAGE);
        // PUT replaces everything; with no URIs at all it empties the playlist.
        let first = chunks.next().unwrap_or(&[]);
        self.send(Method::Put, &path, &json!({ "uris": first }))?;
        for chunk in chunks {
            self.send(Method::Post, &path, &json!({ "uris": chunk }))?;
        }
        Ok(())
    }

    /// Creates a new, empty playlist in the logged-in user's library.
    ///
    /// Spotify allows several playlists with the same name, so calling this
    /// twice makes two. The caller has to remember what it created.
    pub fn create_playlist(
        &mut self,
        name: &str,
        description: &str,
        public: bool,
    ) -> Result<Playlist> {
        self.require_user()?;
        let created: ApiPlaylist = self.post(
            "/me/playlists",
            &json!({ "name": name, "description": description, "public": public }),
        )?;
        Ok(Playlist {
            id: created.id,
            name: created.name,
        })
    }

    /// Replaces the text shown under a playlist's name.
    pub fn set_playlist_description(&mut self, playlist: &str, description: &str) -> Result<()> {
        self.require_user()?;
        let id = spotify_id(playlist, "playlist")?;
        self.send(
            Method::Put,
            &format!("/playlists/{id}"),
            &json!({ "description": description }),
        )
    }

    fn require_user(&self) -> Result<()> {
        if self.is_user() {
            Ok(())
        } else {
            Err(Error::NotLoggedIn)
        }
    }

    /// Whether the user's login includes the permission `scope`, so a
    /// feature can do without it instead of failing. A login that lists no
    /// scopes at all says nothing either way, and counts as having it.
    /// Without a user, the answer is no.
    pub fn has_permission(&self, scope: &str) -> bool {
        match &self.session {
            Session::User { token, .. } => {
                token.scopes.is_empty() || token.scopes.iter().any(|held| held == scope)
            }
            Session::App { .. } => false,
        }
    }

    /// Checks that the user's login covers `scope` before asking Spotify,
    /// which would only answer "forbidden" without saying why.
    fn require_scope(&self, scope: &'static str) -> Result<()> {
        if self.is_user() && !self.has_permission(scope) {
            Err(Error::MissingPermission { scope })
        } else {
            Ok(())
        }
    }

    /// GETs `path` and reads the JSON answer into `T`.
    ///
    /// `T: DeserializeOwned` reads as "any type serde can build from JSON";
    /// the caller picks it by annotating the variable the result goes into.
    fn get<T: DeserializeOwned>(&mut self, path: &str, query: &[(&str, String)]) -> Result<T> {
        let mut response = self.request(Method::Get, path, query, None)?;
        Ok(response.body_mut().read_json()?)
    }

    /// POSTs `body` as JSON and reads the JSON answer into `T`.
    fn post<T: DeserializeOwned>(&mut self, path: &str, body: &Value) -> Result<T> {
        let mut response = self.request(Method::Post, path, &[], Some(body))?;
        Ok(response.body_mut().read_json()?)
    }

    /// Sends `body` as JSON and ignores what comes back.
    fn send(&mut self, method: Method, path: &str, body: &Value) -> Result<()> {
        self.request(method, path, &[], Some(body))?;
        Ok(())
    }

    /// Sends one request, with a valid token, and deals with the two answers
    /// that are worth a second try: an expired token and "slow down".
    fn request(
        &mut self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Response<Body>> {
        let url = format!("{}{}", self.api_url, path);
        let mut renewed_token = false;
        let mut waits = 0;

        loop {
            // After a 401 the token is renewed even if it looked valid.
            let bearer = self.bearer(renewed_token)?;
            let request = match method {
                Method::Get => self
                    .agent
                    .get(&url)
                    .query_pairs(query.iter().map(|(key, value)| (*key, value.as_str())))
                    .header("Authorization", &bearer)
                    .call(),
                Method::Put => self
                    .agent
                    .put(&url)
                    .header("Authorization", &bearer)
                    .send_json(body.unwrap_or(&Value::Null)),
                Method::Post => self
                    .agent
                    .post(&url)
                    .header("Authorization", &bearer)
                    .send_json(body.unwrap_or(&Value::Null)),
            };
            let mut response = request?;

            match response.status().as_u16() {
                200..=299 => return Ok(response),
                401 if !renewed_token => renewed_token = true,
                401 if self.is_user() => return Err(Error::LoginExpired),
                429 => {
                    let wait = retry_after_secs(&response);
                    if waits == RATE_LIMIT_RETRIES || wait > RATE_LIMIT_MAX_WAIT_SECS {
                        return Err(Error::RateLimited {
                            retry_after_secs: wait,
                        });
                    }
                    waits += 1;
                    sleep(Duration::from_secs(wait));
                }
                status => return Err(api_error(status, &mut response)),
            }
        }
    }

    /// The `Authorization` header value for the next request, renewing the
    /// token first when it is about to run out or when `force_renewal` is set.
    fn bearer(&mut self, force_renewal: bool) -> Result<String> {
        let now = unix_now();
        match &mut self.session {
            Session::User { token, store } => {
                if force_renewal || token.needs_refresh(now) {
                    *token = self.auth.refresh(token, now)?;
                    // Save at once: Spotify may have replaced the refresh
                    // token, and the old one no longer works.
                    store.save(token)?;
                }
                Ok(format!("Bearer {}", token.access_token))
            }
            Session::App { token } => {
                let current = match token.take() {
                    Some(current) if !force_renewal && !current.needs_refresh(now) => current,
                    _ => self.auth.app_token(now)?,
                };
                let bearer = format!("Bearer {}", current.access_token);
                *token = Some(current);
                Ok(bearer)
            }
        }
    }
}

/// The playlist fields the client reads, in Spotify's filter syntax.
const PLAYLIST_FIELDS: &str =
    "next,items(item(type,uri,name,is_local,external_ids(isrc),artists(name)))";

fn market_query(market: Option<&str>) -> Vec<(&'static str, String)> {
    market
        .map(|market| ("market", market.to_string()))
        .into_iter()
        .collect()
}

/// How long Spotify asked us to wait, from the `Retry-After` header.
fn retry_after_secs(response: &Response<Body>) -> u64 {
    response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(1)
}

/// Turns an error answer into an [`Error::Api`] carrying Spotify's message.
fn api_error(status: u16, response: &mut Response<Body>) -> Error {
    let body = response.body_mut().read_to_string().unwrap_or_default();
    let message = match serde_json::from_str::<ApiErrorBody>(&body) {
        Ok(parsed) => parsed.error.message,
        Err(_) => body.trim().chars().take(200).collect(),
    };
    Error::Api { status, message }
}

// What follows mirrors the JSON Spotify sends, reduced to the fields used.
// serde fills these in; fields that are not listed are skipped.

/// One page of a longer list.
#[derive(Deserialize)]
struct Page<T> {
    /// Spotify puts `null` where an item is not available, hence `Option`.
    items: Vec<Option<T>>,
    /// Address of the following page; absent on the last one.
    #[serde(default)]
    next: Option<String>,
}

#[derive(Deserialize)]
struct ApiShow {
    id: String,
    name: String,
    #[serde(default)]
    publisher: Option<String>,
    #[serde(default)]
    languages: Vec<String>,
}

impl From<ApiShow> for Show {
    fn from(show: ApiShow) -> Self {
        Show {
            id: show.id,
            name: show.name,
            publisher: show.publisher.unwrap_or_default(),
            languages: show.languages,
        }
    }
}

/// One entry of the list of followed podcasts.
#[derive(Deserialize)]
struct SavedShow {
    /// Absent when the podcast is no longer available.
    #[serde(default)]
    show: Option<ApiShow>,
}

#[derive(Deserialize)]
struct ApiPlaylist {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct ApiEpisode {
    uri: String,
    name: String,
    /// How far the user got. Present only for a logged-in user who granted
    /// the playback position permission.
    #[serde(default)]
    resume_point: Option<ApiResumePoint>,
    #[serde(default)]
    duration_ms: Option<u64>,
    /// `2026-12-08`, or only the month or year when that is all Spotify knows.
    #[serde(default)]
    release_date: Option<String>,
    /// Given when an episode is read by itself.
    #[serde(default)]
    show: Option<ApiShowName>,
}

#[derive(Deserialize)]
struct ApiShowName {
    name: String,
}

impl ApiEpisode {
    fn into_episode(self, show: &str) -> Episode {
        Episode {
            uri: self.uri,
            name: self.name,
            show: show.to_string(),
            finished: self
                .resume_point
                .as_ref()
                .is_some_and(|point| point.fully_played),
            duration_ms: self.duration_ms.unwrap_or(0),
            released_day: self.release_date.as_deref().and_then(parse_date_days),
            resume_position_ms: self
                .resume_point
                .and_then(|point| point.resume_position_ms)
                .unwrap_or(0),
        }
    }
}

#[derive(Deserialize)]
struct ApiResumePoint {
    #[serde(default)]
    fully_played: bool,
    #[serde(default)]
    resume_position_ms: Option<u64>,
}

#[derive(Deserialize)]
struct ShowSearchResponse {
    shows: Page<ApiShow>,
}

#[derive(Deserialize)]
struct ApiArtist {
    name: Option<String>,
}

#[derive(Deserialize)]
struct ApiTrack {
    uri: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    artists: Vec<ApiArtist>,
    /// `track` or `episode`. Only playlists mix the two.
    #[serde(rename = "type", default)]
    kind: String,
    /// A file on the user's own device; it cannot be added to playlists.
    #[serde(default)]
    is_local: bool,
    #[serde(default)]
    album: Option<ApiAlbum>,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    external_ids: Option<ApiExternalIds>,
}

/// Identifiers from outside Spotify. Only the recording code is used.
#[derive(Deserialize)]
struct ApiExternalIds {
    #[serde(default)]
    isrc: Option<String>,
}

#[derive(Deserialize)]
struct ApiAlbum {
    name: String,
}

/// One entry of the recently played list.
#[derive(Deserialize)]
struct ApiPlay {
    played_at: String,
    track: Option<ApiTrack>,
    #[serde(default)]
    context: Option<ApiContext>,
}

/// Where something was played from.
#[derive(Deserialize)]
struct ApiContext {
    #[serde(default)]
    uri: Option<String>,
}

impl ApiPlay {
    fn into_play(self) -> Option<Play> {
        let track = self.track?;
        Some(Play {
            context_uri: self.context.and_then(|context| context.uri),
            played_at: self.played_at,
            album: track.album.as_ref().map(|album| album.name.clone()),
            duration_ms: track.duration_ms.unwrap_or(0),
            track: track.into_track()?,
        })
    }
}

impl ApiTrack {
    fn into_track(self) -> Option<Track> {
        Some(Track {
            uri: self.uri?,
            name: self.name,
            artists: self
                .artists
                .into_iter()
                .filter_map(|artist| artist.name)
                .collect(),
            isrc: self.external_ids.and_then(|ids| ids.isrc),
        })
    }
}

#[derive(Deserialize)]
struct SearchResponse {
    tracks: Page<ApiTrack>,
}

#[derive(Deserialize)]
struct PlaylistEntry {
    item: Option<ApiTrack>,
}

#[derive(Deserialize)]
struct ApiErrorBody {
    error: ApiErrorDetail,
}

#[derive(Deserialize)]
struct ApiErrorDetail {
    message: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::tests::spotify_config;
    use mockito::{Matcher, Server};

    const SHOW_ID: &str = "6BRSvIBNQnB68GuoXJRCnQ";
    const PLAYLIST_ID: &str = "34nCFkIuIkiFF4W5dJKiTi";

    /// Everything a test needs: a fake Spotify and a client pointed at it.
    struct Fixture {
        server: mockito::ServerGuard,
        client: SpotifyClient,
        store: TokenStore,
        _folder: tempfile::TempDir,
    }

    /// A client for a logged-in user whose access token is still valid.
    fn user() -> Fixture {
        user_with_token_expiring_at(unix_now() + 3_600)
    }

    fn user_with_token_expiring_at(expires_at: u64) -> Fixture {
        let server = Server::new();
        let folder = tempfile::tempdir().unwrap();
        let store = TokenStore::new(folder.path().join("token.json"));
        store
            .save(&UserToken {
                access_token: "user-access".to_string(),
                refresh_token: "user-refresh".to_string(),
                expires_at,
                authorized_at: 1_000,
                scopes: vec![],
            })
            .unwrap();
        let auth = Authenticator::new(&spotify_config()).with_accounts_url(server.url());
        let client = SpotifyClient::for_user(auth, store.clone())
            .unwrap()
            .with_api_url(server.url());
        Fixture {
            server,
            client,
            store,
            _folder: folder,
        }
    }

    fn track_json(n: usize) -> String {
        format!(
            r#"{{"uri":"spotify:track:{n}","name":"Song {n}","type":"track","artists":[{{"name":"Artist {n}"}}]}}"#
        )
    }

    fn page_json(items: &[String], next: Option<&str>) -> String {
        let next = next.map_or("null".to_string(), |url| format!("{url:?}"));
        format!(r#"{{"items":[{}],"next":{next}}}"#, items.join(","))
    }

    fn uris(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|track| track.uri.as_str()).collect()
    }

    #[test]
    fn looks_up_a_show_from_a_share_link() {
        let mut fx = user();
        let mock = fx
            .server
            .mock("GET", format!("/shows/{SHOW_ID}").as_str())
            .match_header("authorization", "Bearer user-access")
            .match_query(Matcher::UrlEncoded("market".into(), "IT".into()))
            .with_body(format!(
                r#"{{"id":"{SHOW_ID}","name":"NPR News Now","publisher":"NPR"}}"#
            ))
            .create();

        let link = format!("https://open.spotify.com/show/{SHOW_ID}?si=abc");
        let show = fx.client.show(&link, Some("IT")).unwrap();

        mock.assert();
        assert_eq!(show.id, SHOW_ID);
        assert_eq!(show.name, "NPR News Now");
    }

    #[test]
    fn lists_the_newest_episodes_and_skips_unavailable_ones() {
        let mut fx = user();
        let mock = fx
            .server
            .mock("GET", format!("/shows/{SHOW_ID}/episodes").as_str())
            .match_query(Matcher::UrlEncoded("limit".into(), "2".into()))
            .with_body(
                r#"{"items":[
                    {"uri":"spotify:episode:a","name":"2pm headlines","release_date":"2026-12-08",
                     "duration_ms":300000,
                     "resume_point":{"fully_played":false,"resume_position_ms":120000}},
                    null
                ],"next":null}"#,
            )
            .create();
        let show = Show {
            id: SHOW_ID.to_string(),
            name: "NPR News Now".to_string(),
            ..Show::default()
        };

        let episodes = fx.client.show_episodes(&show, 2, 0, None).unwrap();

        mock.assert();
        assert_eq!(
            episodes,
            [Episode {
                uri: "spotify:episode:a".to_string(),
                name: "2pm headlines".to_string(),
                show: "NPR News Now".to_string(),
                finished: false,
                duration_ms: 300_000,
                released_day: Some(crate::time::days_from_civil(2026, 12, 8)),
                resume_position_ms: 120_000,
            }]
        );
    }

    #[test]
    fn top_tracks_are_fetched_page_by_page() {
        let mut fx = user();
        let first: Vec<String> = (1..=50).map(track_json).collect();
        let second: Vec<String> = (51..=60).map(track_json).collect();
        let page = |offset: &str, limit: &str| {
            Matcher::AllOf(vec![
                Matcher::UrlEncoded("time_range".into(), "medium_term".into()),
                Matcher::UrlEncoded("offset".into(), offset.into()),
                Matcher::UrlEncoded("limit".into(), limit.into()),
            ])
        };
        let first_page = fx
            .server
            .mock("GET", "/me/top/tracks")
            .match_query(page("0", "50"))
            .with_body(page_json(&first, Some("more")))
            .create();
        let second_page = fx
            .server
            .mock("GET", "/me/top/tracks")
            .match_query(page("50", "10"))
            .with_body(page_json(&second, None))
            .create();

        let tracks = fx.client.top_tracks(TimeRange::Medium, 60).unwrap();

        first_page.assert();
        second_page.assert();
        assert_eq!(tracks.len(), 60);
        assert_eq!(tracks[0].uri, "spotify:track:1");
        assert_eq!(tracks[0].artists, ["Artist 1"]);
        assert_eq!(tracks[59].uri, "spotify:track:60");
    }

    #[test]
    fn top_tracks_stop_when_spotify_has_no_more() {
        let mut fx = user();
        let only: Vec<String> = (1..=3).map(track_json).collect();
        let mock = fx
            .server
            .mock("GET", "/me/top/tracks")
            .match_query(Matcher::Any)
            .with_body(page_json(&only, None))
            .expect(1)
            .create();

        let tracks = fx.client.top_tracks(TimeRange::Short, 30).unwrap();

        mock.assert();
        assert_eq!(tracks.len(), 3);
    }

    #[test]
    fn followed_shows_are_read_page_by_page_and_gaps_are_skipped() {
        let mut fx = user();
        let page = |offset: &str| {
            Matcher::AllOf(vec![
                Matcher::UrlEncoded("offset".into(), offset.into()),
                Matcher::UrlEncoded("limit".into(), "50".into()),
            ])
        };
        // Four entries, two of them without a show to read.
        let first_page = fx
            .server
            .mock("GET", "/me/shows")
            .match_header("authorization", "Bearer user-access")
            .match_query(page("0"))
            .with_body(
                r#"{"href":"x","limit":50,"offset":0,"total":5,"previous":null,"next":"more",
                    "items":[
                    {"added_at":"2026-12-01T07:00:00Z",
                     "show":{"id":"showA","name":"Morning News","total_episodes":900}},
                    null,
                    {"added_at":"2026-11-20T07:00:00Z","show":null},
                    {"added_at":"2026-11-02T07:00:00Z","show":{"id":"showB","name":"Long Talks"}}
                ]}"#,
            )
            .create();
        // The next page starts after the four entries received, gaps included.
        let second_page = fx
            .server
            .mock("GET", "/me/shows")
            .match_query(page("4"))
            .with_body(
                r#"{"next":null,"items":[
                    {"added_at":"2026-10-01T07:00:00Z","show":{"id":"showC","name":"History"}}
                ]}"#,
            )
            .create();

        let shows = fx.client.followed_shows().unwrap();

        first_page.assert();
        second_page.assert();
        let found: Vec<(&str, &str)> = shows
            .iter()
            .map(|show| (show.id.as_str(), show.name.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("showA", "Morning News"),
                ("showB", "Long Talks"),
                ("showC", "History")
            ]
        );
    }

    #[test]
    fn following_no_shows_gives_an_empty_list() {
        let mut fx = user();
        let mock = fx
            .server
            .mock("GET", "/me/shows")
            .match_query(Matcher::Any)
            .with_body(r#"{"items":[],"next":null,"total":0}"#)
            .expect(1)
            .create();

        let shows = fx.client.followed_shows().unwrap();

        mock.assert();
        assert!(shows.is_empty());
    }

    #[test]
    fn reads_one_episode_with_how_far_the_user_got() {
        let mut fx = user();
        let mock = fx
            .server
            .mock("GET", "/episodes/abc")
            .with_body(
                r#"{"uri":"spotify:episode:abc","name":"Monday","duration_ms":600000,
                    "release_date":"2026-12-07","show":{"name":"Start"},
                    "resume_point":{"fully_played":false,"resume_position_ms":420000}}"#,
            )
            .create();

        let episode = fx.client.episode("spotify:episode:abc", None).unwrap();

        mock.assert();
        assert_eq!(episode.show, "Start");
        assert_eq!(episode.resume_position_ms, 420_000);
        assert_eq!(episode.duration_ms, 600_000);
    }

    #[test]
    fn recently_played_returns_plays_newest_first() {
        let mut fx = user();
        let mock = fx
            .server
            .mock("GET", "/me/player/recently-played")
            .match_header("authorization", "Bearer user-access")
            .match_query(Matcher::UrlEncoded("limit".into(), "50".into()))
            .with_body(
                r#"{"items":[
                    {"played_at":"2026-12-08T19:04:11.123Z","context":null,
                     "track":{"uri":"spotify:track:b","name":"Newer","type":"track",
                              "duration_ms":201000,"album":{"name":"The Album"},
                              "artists":[{"name":"One"},{"name":"Two"}]}},
                    {"played_at":"2026-12-08T19:00:00Z",
                     "context":{"type":"playlist","uri":"spotify:playlist:p"},
                     "track":{"uri":"spotify:track:a","name":"Older","artists":[]}},
                    {"played_at":"2026-12-08T18:00:00Z","track":null}
                ],"next":null,"cursors":{"after":"1","before":"2"},"limit":50}"#,
            )
            .create();

        // Asking for more than Spotify keeps is cut down to its maximum.
        let plays = fx.client.recently_played(200).unwrap();

        mock.assert();
        assert_eq!(plays.len(), 2);
        assert_eq!(plays[0].played_at, "2026-12-08T19:04:11.123Z");
        assert_eq!(plays[0].track.uri, "spotify:track:b");
        assert_eq!(plays[0].track.artists, ["One", "Two"]);
        assert_eq!(plays[0].album.as_deref(), Some("The Album"));
        assert_eq!(plays[0].duration_ms, 201_000);
        assert_eq!(plays[1].album, None);
        assert_eq!(plays[1].duration_ms, 0);
        assert_eq!(plays[0].context_uri, None);
        assert_eq!(plays[1].context_uri.as_deref(), Some("spotify:playlist:p"));
    }

    #[test]
    fn a_login_without_the_permission_is_refused_before_asking_spotify() {
        let fx = user();
        let mut token = fx.store.load().unwrap().unwrap();
        token.scopes = vec!["user-top-read".to_string()];
        fx.store.save(&token).unwrap();
        let auth = Authenticator::new(&spotify_config()).with_accounts_url(fx.server.url());
        let mut client = SpotifyClient::for_user(auth, fx.store.clone())
            .unwrap()
            .with_api_url(fx.server.url());

        assert!(client.has_permission("user-top-read"));
        assert!(!client.has_permission("user-read-recently-played"));

        // No mock is set up: a request would come back as an API error.
        let error = client.recently_played(50).unwrap_err();
        assert!(
            matches!(error, Error::MissingPermission { scope } if scope == "user-read-recently-played"),
            "{error}"
        );
        assert!(error.to_string().contains("scaletta auth login"), "{error}");

        let error = client.followed_shows().unwrap_err();
        assert!(
            matches!(error, Error::MissingPermission { scope } if scope == "user-library-read"),
            "{error}"
        );
    }

    #[test]
    fn search_caps_the_limit_at_what_spotify_allows() {
        let mut fx = user();
        let mock = fx
            .server
            .mock("GET", "/search")
            .match_query(Matcher::AllOf(vec![
                Matcher::UrlEncoded("q".into(), "genre:\"indie pop\"".into()),
                Matcher::UrlEncoded("type".into(), "track".into()),
                Matcher::UrlEncoded("limit".into(), "10".into()),
                Matcher::UrlEncoded("market".into(), "IT".into()),
            ]))
            .with_body(format!(
                r#"{{"tracks":{}}}"#,
                page_json(&[track_json(7)], None)
            ))
            .create();

        let tracks = fx
            .client
            .search_tracks("genre:\"indie pop\"", 25, Some("IT"))
            .unwrap();

        mock.assert();
        assert_eq!(uris(&tracks), ["spotify:track:7"]);
    }

    #[test]
    fn playlist_tracks_follow_pages_and_keep_only_songs() {
        let mut fx = user();
        let path = format!("/playlists/{PLAYLIST_ID}/items");
        let entry = |item: String| format!(r#"{{"item":{item}}}"#);
        let first = [
            entry(track_json(1)),
            // An episode, as Spotify sends it when fields are filtered.
            entry(r#"{"uri":"spotify:episode:e","name":"News","type":"episode","artists":[{"name":null}]}"#.into()),
            entry(r#"{"uri":"spotify:local:x","name":"My rip","type":"track","is_local":true,"artists":[]}"#.into()),
            entry("null".into()),
        ];
        let first_page = fx
            .server
            .mock("GET", path.as_str())
            .match_query(Matcher::AllOf(vec![
                Matcher::UrlEncoded("offset".into(), "0".into()),
                Matcher::UrlEncoded("limit".into(), "100".into()),
                Matcher::UrlEncoded("fields".into(), PLAYLIST_FIELDS.into()),
            ]))
            .with_body(page_json(&first, Some("https://next")))
            .create();
        let second_page = fx
            .server
            .mock("GET", path.as_str())
            .match_query(Matcher::UrlEncoded("offset".into(), "4".into()))
            .with_body(page_json(&[entry(track_json(2))], None))
            .create();

        let tracks = fx.client.playlist_tracks(PLAYLIST_ID).unwrap();

        first_page.assert();
        second_page.assert();
        assert_eq!(uris(&tracks), ["spotify:track:1", "spotify:track:2"]);
    }

    #[test]
    fn replacing_a_playlist_sends_100_items_at_a_time() {
        let mut fx = user();
        let path = format!("/playlists/{PLAYLIST_ID}/items");
        let all: Vec<String> = (1..=150).map(|n| format!("spotify:track:{n}")).collect();
        let replace = fx
            .server
            .mock("PUT", path.as_str())
            .match_header("authorization", "Bearer user-access")
            .match_body(Matcher::Json(json!({ "uris": all[..100] })))
            .with_body(r#"{"snapshot_id":"s1"}"#)
            .create();
        let append = fx
            .server
            .mock("POST", path.as_str())
            .match_body(Matcher::Json(json!({ "uris": all[100..] })))
            .with_status(201)
            .with_body(r#"{"snapshot_id":"s2"}"#)
            .create();

        fx.client.replace_playlist_items(PLAYLIST_ID, &all).unwrap();

        replace.assert();
        append.assert();
    }

    #[test]
    fn episodes_can_be_paged_and_say_whether_they_were_finished() {
        let mut fx = user();
        let mock = fx
            .server
            .mock("GET", format!("/shows/{SHOW_ID}/episodes").as_str())
            .match_query(Matcher::AllOf(vec![
                Matcher::UrlEncoded("limit".into(), "50".into()),
                Matcher::UrlEncoded("offset".into(), "50".into()),
            ]))
            .with_body(
                r#"{"items":[
                    {"uri":"spotify:episode:a","name":"Heard",
                     "resume_point":{"fully_played":true,"resume_position_ms":0}},
                    {"uri":"spotify:episode:b","name":"Half heard",
                     "resume_point":{"fully_played":false,"resume_position_ms":90000}},
                    {"uri":"spotify:episode:c","name":"No information"}
                ],"next":null}"#,
            )
            .create();
        let show = Show {
            id: SHOW_ID.to_string(),
            name: "Talk".to_string(),
            ..Show::default()
        };

        // Asking for more than a page holds is cut down to Spotify's maximum.
        let episodes = fx.client.show_episodes(&show, 200, 50, None).unwrap();

        mock.assert();
        let finished: Vec<(&str, bool)> = episodes
            .iter()
            .map(|episode| (episode.name.as_str(), episode.finished))
            .collect();
        assert_eq!(
            finished,
            [
                ("Heard", true),
                ("Half heard", false),
                ("No information", false)
            ]
        );
    }

    #[test]
    fn finished_episodes_are_known_only_with_the_permission() {
        let with_scopes = |scopes: &[&str]| {
            let fx = user();
            let mut token = fx.store.load().unwrap().unwrap();
            token.scopes = scopes.iter().map(|scope| scope.to_string()).collect();
            fx.store.save(&token).unwrap();
            let auth = Authenticator::new(&spotify_config());
            SpotifyClient::for_user(auth, fx.store.clone())
                .unwrap()
                .knows_finished_episodes()
        };

        assert!(with_scopes(&[
            "user-top-read",
            "user-read-playback-position"
        ]));
        assert!(!with_scopes(&["user-top-read"]));
        assert!(!with_scopes(&[]));
        let app = SpotifyClient::for_app(Authenticator::new(&spotify_config()));
        assert!(!app.knows_finished_episodes());
    }

    #[test]
    fn searches_for_shows_by_name() {
        let mut fx = user();
        let mock = fx
            .server
            .mock("GET", "/search")
            .match_query(Matcher::AllOf(vec![
                Matcher::UrlEncoded("q".into(), "freakonomics".into()),
                Matcher::UrlEncoded("type".into(), "show".into()),
                Matcher::UrlEncoded("limit".into(), "5".into()),
            ]))
            .with_body(
                r#"{"shows":{"items":[
                    {"id":"6z4NLXyHPga1UmSJsPK7G1","name":"Freakonomics Radio","publisher":"x"},
                    null,
                    {"id":"1JoJkEnjPTOaMi5z2aAHf5","name":"Freakonomics, M.D."}
                ],"next":null}}"#,
            )
            .create();

        let shows = fx.client.search_shows("freakonomics", 5, None).unwrap();

        mock.assert();
        let names: Vec<&str> = shows.iter().map(|show| show.name.as_str()).collect();
        assert_eq!(names, ["Freakonomics Radio", "Freakonomics, M.D."]);
        assert_eq!(shows[0].id, "6z4NLXyHPga1UmSJsPK7G1");
    }

    #[test]
    fn tracks_carry_their_recording_code_when_spotify_gives_one() {
        let mut fx = user();
        fx.server
            .mock("GET", "/search")
            .match_query(Matcher::Any)
            .with_body(
                r#"{"tracks":{"items":[
                    {"uri":"spotify:track:a","name":"Coded","artists":[],
                     "external_ids":{"isrc":"USRC12601916"}},
                    {"uri":"spotify:track:b","name":"No code","artists":[],"external_ids":{}},
                    {"uri":"spotify:track:c","name":"No ids at all","artists":[]}
                ],"next":null}}"#,
            )
            .create();

        let tracks = fx.client.search_tracks("x", 3, None).unwrap();
        let codes: Vec<Option<&str>> = tracks.iter().map(|track| track.isrc.as_deref()).collect();
        assert_eq!(codes, [Some("USRC12601916"), None, None]);
    }

    #[test]
    fn sets_a_playlists_description() {
        let mut fx = user();
        let mock = fx
            .server
            .mock("PUT", format!("/playlists/{PLAYLIST_ID}").as_str())
            .match_header("authorization", "Bearer user-access")
            .match_body(Matcher::Json(json!({ "description": "19 songs." })))
            .create();

        fx.client
            .set_playlist_description(PLAYLIST_ID, "19 songs.")
            .unwrap();

        mock.assert();
    }

    #[test]
    fn creates_a_playlist_and_returns_its_id() {
        let mut fx = user();
        let mock = fx
            .server
            .mock("POST", "/me/playlists")
            .match_header("authorization", "Bearer user-access")
            .match_body(Matcher::Json(json!({
                "name": "Top tracks 2026-11",
                "description": "Saved by scaletta",
                "public": false,
            })))
            .with_status(201)
            .with_body(r#"{"id":"3cEYpjA9oz9GiPac4AsH4n","name":"Top tracks 2026-11","public":false,"uri":"spotify:playlist:3cEYpjA9oz9GiPac4AsH4n"}"#)
            .create();

        let playlist = fx
            .client
            .create_playlist("Top tracks 2026-11", "Saved by scaletta", false)
            .unwrap();

        mock.assert();
        assert_eq!(
            playlist,
            Playlist {
                id: "3cEYpjA9oz9GiPac4AsH4n".to_string(),
                name: "Top tracks 2026-11".to_string(),
            }
        );
    }

    #[test]
    fn replacing_with_nothing_empties_the_playlist() {
        let mut fx = user();
        let replace = fx
            .server
            .mock("PUT", format!("/playlists/{PLAYLIST_ID}/items").as_str())
            .match_body(Matcher::Json(json!({ "uris": [] })))
            .with_body(r#"{"snapshot_id":"s1"}"#)
            .create();

        fx.client.replace_playlist_items(PLAYLIST_ID, &[]).unwrap();

        replace.assert();
    }

    #[test]
    fn an_expiring_token_is_renewed_and_saved_before_the_request() {
        let mut fx = user_with_token_expiring_at(unix_now() + 5);
        let renewal = fx
            .server
            .mock("POST", "/api/token")
            .match_body(Matcher::UrlEncoded("refresh_token".into(), "user-refresh".into()))
            .with_body(r#"{"access_token":"fresh-access","expires_in":3600,"refresh_token":"fresh-refresh"}"#)
            .create();
        let search = fx
            .server
            .mock("GET", "/search")
            .match_query(Matcher::Any)
            .match_header("authorization", "Bearer fresh-access")
            .with_body(format!(r#"{{"tracks":{}}}"#, page_json(&[], None)))
            .create();

        fx.client.search_tracks("x", 1, None).unwrap();

        renewal.assert();
        search.assert();
        let saved = fx.store.load().unwrap().unwrap();
        assert_eq!(saved.access_token, "fresh-access");
        assert_eq!(saved.refresh_token, "fresh-refresh");
        assert_eq!(saved.authorized_at, 1_000);
    }

    #[test]
    fn a_rejected_token_is_renewed_once_and_the_request_repeated() {
        let mut fx = user();
        let rejected = fx
            .server
            .mock("GET", "/search")
            .match_query(Matcher::Any)
            .match_header("authorization", "Bearer user-access")
            .with_status(401)
            .with_body(r#"{"error":{"status":401,"message":"The access token expired"}}"#)
            .create();
        let renewal = fx
            .server
            .mock("POST", "/api/token")
            .with_body(r#"{"access_token":"fresh-access","expires_in":3600}"#)
            .create();
        let accepted = fx
            .server
            .mock("GET", "/search")
            .match_query(Matcher::Any)
            .match_header("authorization", "Bearer fresh-access")
            .with_body(format!(
                r#"{{"tracks":{}}}"#,
                page_json(&[track_json(1)], None)
            ))
            .create();

        let tracks = fx.client.search_tracks("x", 1, None).unwrap();

        rejected.assert();
        renewal.assert();
        accepted.assert();
        assert_eq!(tracks.len(), 1);
    }

    #[test]
    fn a_token_rejected_twice_means_logging_in_again() {
        let mut fx = user();
        fx.server
            .mock("GET", "/search")
            .match_query(Matcher::Any)
            .with_status(401)
            .with_body(r#"{"error":{"status":401,"message":"nope"}}"#)
            .expect(2)
            .create();
        fx.server
            .mock("POST", "/api/token")
            .with_body(r#"{"access_token":"fresh-access","expires_in":3600}"#)
            .create();

        let error = fx.client.search_tracks("x", 1, None).unwrap_err();
        assert!(matches!(error, Error::LoginExpired), "{error}");
    }

    #[test]
    fn waits_and_retries_when_told_to_slow_down() {
        let mut fx = user();
        // mockito serves the oldest matching mock that still has calls left.
        let slow_down = fx
            .server
            .mock("GET", "/search")
            .match_query(Matcher::Any)
            .with_status(429)
            .with_header("retry-after", "0")
            .expect(1)
            .create();
        let ok = fx
            .server
            .mock("GET", "/search")
            .match_query(Matcher::Any)
            .with_body(format!(
                r#"{{"tracks":{}}}"#,
                page_json(&[track_json(1)], None)
            ))
            .expect(1)
            .create();

        let tracks = fx.client.search_tracks("x", 1, None).unwrap();

        slow_down.assert();
        ok.assert();
        assert_eq!(tracks.len(), 1);
    }

    #[test]
    fn a_long_rate_limit_is_reported_instead_of_waited_out() {
        let mut fx = user();
        fx.server
            .mock("GET", "/search")
            .match_query(Matcher::Any)
            .with_status(429)
            .with_header("retry-after", "3600")
            .create();

        let error = fx.client.search_tracks("x", 1, None).unwrap_err();
        assert!(
            matches!(
                error,
                Error::RateLimited {
                    retry_after_secs: 3600
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn error_answers_carry_spotifys_message() {
        let mut fx = user();
        fx.server
            .mock("GET", format!("/shows/{SHOW_ID}").as_str())
            .with_status(403)
            .with_body(r#"{"error":{"status":403,"message":"User not registered in the Developer Dashboard"}}"#)
            .create();

        let error = fx.client.show(SHOW_ID, None).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Spotify answered 403: User not registered in the Developer Dashboard"
        );
    }

    #[test]
    fn bad_ids_are_refused_before_any_request_is_made() {
        let mut fx = user();
        let error = fx.client.show("../me", None).unwrap_err();
        assert!(
            matches!(error, Error::InvalidId { kind: "show", .. }),
            "{error}"
        );
    }

    #[test]
    fn without_a_saved_login_there_is_no_user_client() {
        let folder = tempfile::tempdir().unwrap();
        let store = TokenStore::new(folder.path().join("token.json"));
        let auth = Authenticator::new(&spotify_config());

        let error = SpotifyClient::for_user(auth, store).err().unwrap();
        assert!(matches!(error, Error::NotLoggedIn), "{error}");
    }

    #[test]
    fn app_client_fetches_its_token_once_and_reuses_it() {
        let mut server = Server::new();
        let token = server
            .mock("POST", "/api/token")
            .match_body(Matcher::UrlEncoded(
                "grant_type".into(),
                "client_credentials".into(),
            ))
            .with_body(r#"{"access_token":"app-access","expires_in":3600}"#)
            .expect(1)
            .create();
        let search = server
            .mock("GET", "/search")
            .match_query(Matcher::Any)
            .match_header("authorization", "Bearer app-access")
            .with_body(format!(r#"{{"tracks":{}}}"#, page_json(&[], None)))
            .expect(2)
            .create();
        let auth = Authenticator::new(&spotify_config()).with_accounts_url(server.url());
        let mut client = SpotifyClient::for_app(auth).with_api_url(server.url());

        client.search_tracks("a", 1, None).unwrap();
        client.search_tracks("b", 1, None).unwrap();

        token.assert();
        search.assert();
    }

    #[test]
    fn app_client_cannot_do_personal_things() {
        let auth = Authenticator::new(&spotify_config());
        let mut client = SpotifyClient::for_app(auth);

        let error = client.top_tracks(TimeRange::Short, 5).unwrap_err();
        assert!(matches!(error, Error::NotLoggedIn), "{error}");
        let error = client.replace_playlist_items(PLAYLIST_ID, &[]).unwrap_err();
        assert!(matches!(error, Error::NotLoggedIn), "{error}");
        let error = client.recently_played(10).unwrap_err();
        assert!(matches!(error, Error::NotLoggedIn), "{error}");
        let error = client.followed_shows().unwrap_err();
        assert!(matches!(error, Error::NotLoggedIn), "{error}");
        let error = client.create_playlist("x", "", false).unwrap_err();
        assert!(matches!(error, Error::NotLoggedIn), "{error}");
        let error = client
            .set_playlist_description(PLAYLIST_ID, "x")
            .unwrap_err();
        assert!(matches!(error, Error::NotLoggedIn), "{error}");
    }
}
