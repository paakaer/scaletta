//! Checks against the real Spotify, to catch the API changing under us.
//!
//! These are skipped by `cargo test` because they need network access and
//! the credentials of a Spotify developer app (from `config.toml`, or from
//! `SCALETTA_CLIENT_ID` and `SCALETTA_CLIENT_SECRET`). No user login is
//! needed. Run them with:
//!
//! ```text
//! cargo test -p scaletta-core --test live -- --ignored
//! ```

use scaletta_core::{Authenticator, Config, Paths, SpotifyClient};

/// NPR News Now: publishes every hour, so there is always a recent episode.
const SHOW_ID: &str = "6BRSvIBNQnB68GuoXJRCnQ";

fn app_client() -> SpotifyClient {
    let paths = Paths::locate().expect("a place for the configuration");
    let config = Config::load(&paths).expect("Spotify app credentials");
    SpotifyClient::for_app(Authenticator::new(&config.spotify))
}

#[test]
#[ignore = "talks to the real Spotify"]
fn reads_a_show_and_its_newest_episodes() {
    let mut client = app_client();

    let show = client.show(SHOW_ID, Some("US")).unwrap();
    assert_eq!(show.id, SHOW_ID);
    assert_eq!(show.name, "NPR News Now");
    // The podcast rotation's discovery matches on these.
    assert_eq!(show.publisher, "NPR");
    assert!(
        show.languages.iter().any(|tag| tag.starts_with("en")),
        "{show:?}"
    );

    let episodes = client.show_episodes(&show, 2, 0, Some("US")).unwrap();
    assert!(!episodes.is_empty());
    assert!(episodes.len() <= 2);
    for episode in &episodes {
        assert!(episode.uri.starts_with("spotify:episode:"), "{episode:?}");
        assert!(!episode.name.is_empty(), "{episode:?}");
        assert_eq!(episode.show, "NPR News Now");
        // The podcast rotation needs both.
        assert!(episode.duration_ms > 0, "{episode:?}");
        assert!(episode.released_day.is_some(), "{episode:?}");
    }
}

#[test]
#[ignore = "talks to the real Spotify"]
fn searches_for_tracks_by_genre() {
    let mut client = app_client();

    let tracks = client.search_tracks("genre:pop", 5, Some("US")).unwrap();
    assert!(!tracks.is_empty());
    assert!(tracks.len() <= 5);
    for track in &tracks {
        assert!(track.uri.starts_with("spotify:track:"), "{track:?}");
        assert!(!track.name.is_empty(), "{track:?}");
        assert!(!track.artists.is_empty(), "{track:?}");
    }
}

#[test]
#[ignore = "talks to the real Spotify"]
fn asking_for_too_many_results_still_works() {
    let mut client = app_client();

    // Spotify answers "Invalid limit" above 10; the client must cap it.
    let tracks = client.search_tracks("genre:rock", 50, Some("US")).unwrap();
    assert!(!tracks.is_empty());
    assert!(tracks.len() <= 10);
}

#[test]
#[ignore = "talks to the real Spotify"]
fn unknown_shows_are_reported_with_spotifys_message() {
    let mut client = app_client();

    let error = client
        .show("0000000000000000000000", Some("US"))
        .unwrap_err();
    let message = error.to_string();
    assert!(message.starts_with("Spotify answered 4"), "{message}");
}

/// Set `SCALETTA_TEST_PLAYLIST` to a public playlist to include this check.
#[test]
#[ignore = "talks to the real Spotify"]
fn reads_the_songs_of_a_public_playlist() {
    let Ok(playlist) = std::env::var("SCALETTA_TEST_PLAYLIST") else {
        eprintln!("SCALETTA_TEST_PLAYLIST is not set; nothing checked");
        return;
    };
    let mut client = app_client();

    let tracks = client.playlist_tracks(&playlist).unwrap();
    assert!(!tracks.is_empty());
    for track in &tracks {
        assert!(track.uri.starts_with("spotify:track:"), "{track:?}");
    }
}
