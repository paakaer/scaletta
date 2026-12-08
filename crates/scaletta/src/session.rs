//! Getting ready to talk to Spotify. Shared by every group of commands.

use anyhow::Result;
use scaletta_core::{
    Authenticator, Config, Error, Paths, SpotifyClient, SpotifyConfig, TokenStore,
};

/// Finds scaletta's folder and reads the settings in it.
pub fn load_config() -> Result<(Paths, Config)> {
    let paths = Paths::locate()?;
    let config = Config::load(&paths)?;
    Ok((paths, config))
}

/// A client for the logged-in user, or for the app alone when nobody is
/// logged in. The app alone can read Spotify's public catalogue, which is
/// enough for everything that does not touch the user's own data.
pub fn client(spotify: &SpotifyConfig, paths: &Paths) -> Result<SpotifyClient> {
    let auth = Authenticator::new(spotify);
    let store = TokenStore::new(paths.token_file());
    match SpotifyClient::for_user(auth.clone(), store) {
        Ok(client) => Ok(client),
        Err(Error::NotLoggedIn) => Ok(SpotifyClient::for_app(auth)),
        Err(error) => Err(error.into()),
    }
}
