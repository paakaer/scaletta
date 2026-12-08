use std::fmt;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Spotify ends a login 180 days after the user approved it in the browser.
/// Refreshing the access token does not extend this.
pub const LOGIN_LIFETIME_SECS: u64 = 180 * 24 * 60 * 60;

/// Treat an access token as used up this long before it really expires, so a
/// request that is about to be sent does not arrive with a dead token.
const REFRESH_MARGIN_SECS: u64 = 60;

/// Seconds since 1970, the unit every timestamp in this crate uses.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// What Spotify hands out after the user logs in.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserToken {
    /// Sent with every API request. Lasts about an hour.
    pub access_token: String,
    /// Exchanged for a new access token when the old one runs out.
    pub refresh_token: String,
    /// When the access token stops working.
    pub expires_at: u64,
    /// When the user approved the login in the browser.
    pub authorized_at: u64,
    /// What the user allowed scaletta to do.
    pub scopes: Vec<String>,
}

impl UserToken {
    pub fn needs_refresh(&self, now: u64) -> bool {
        now + REFRESH_MARGIN_SECS >= self.expires_at
    }

    /// When the user has to log in through the browser again.
    pub fn login_expires_at(&self) -> u64 {
        self.authorized_at + LOGIN_LIFETIME_SECS
    }

    /// Whole days left before the browser login is needed again.
    pub fn login_days_left(&self, now: u64) -> u64 {
        self.login_expires_at().saturating_sub(now) / (24 * 60 * 60)
    }

    /// The entries of `wanted` this login was not granted.
    pub fn missing_scopes<'a>(&self, wanted: &[&'a str]) -> Vec<&'a str> {
        wanted
            .iter()
            .copied()
            .filter(|scope| !self.scopes.iter().any(|granted| granted == scope))
            .collect()
    }
}

/// Written by hand so the tokens can never end up in a log or error message.
impl fmt::Debug for UserToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UserToken")
            .field("access_token", &"<hidden>")
            .field("refresh_token", &"<hidden>")
            .field("expires_at", &self.expires_at)
            .field("authorized_at", &self.authorized_at)
            .field("scopes", &self.scopes)
            .finish()
    }
}

/// A token for the app itself, with no user behind it. It can read Spotify's
/// public catalogue but nothing personal.
#[derive(Clone)]
pub struct AppToken {
    pub access_token: String,
    pub expires_at: u64,
}

impl AppToken {
    pub fn needs_refresh(&self, now: u64) -> bool {
        now + REFRESH_MARGIN_SECS >= self.expires_at
    }
}

impl fmt::Debug for AppToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppToken")
            .field("access_token", &"<hidden>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// The file the user's login is kept in between runs.
#[derive(Debug, Clone)]
pub struct TokenStore {
    path: PathBuf,
}

impl TokenStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        TokenStore { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns `None` when nobody has logged in yet.
    pub fn load(&self) -> Result<Option<UserToken>> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(self.file_error("read", source)),
        };
        let token = serde_json::from_str(&text).map_err(|error| Error::FileFormat {
            path: self.path.clone(),
            message: format!("{error}; run `scaletta auth login` to replace it"),
        })?;
        Ok(Some(token))
    }

    /// Writes the token so that only the current user can read it.
    ///
    /// The data goes to a temporary file first and is then renamed into
    /// place, so a crash halfway through cannot leave a broken token file.
    pub fn save(&self, token: &UserToken) -> Result<()> {
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder).map_err(|source| Error::File {
                action: "create",
                path: folder.to_path_buf(),
                source,
            })?;
        }

        let json = serde_json::to_string_pretty(token).map_err(|error| Error::FileFormat {
            path: self.path.clone(),
            message: error.to_string(),
        })?;

        let temporary = self.path.with_extension("json.tmp");
        // Remove a leftover so the file is created fresh, with our permissions.
        let _ = fs::remove_file(&temporary);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let written = options
            .open(&temporary)
            .and_then(|mut file| {
                file.write_all(json.as_bytes())?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&temporary, &self.path));
        written.map_err(|source| self.file_error("write", source))
    }

    /// Forgets the login. Returns whether there was one.
    pub fn clear(&self) -> Result<bool> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(source) => Err(self.file_error("delete", source)),
        }
    }

    fn file_error(&self, action: &'static str, source: std::io::Error) -> Error {
        Error::File {
            action,
            path: self.path.clone(),
            source,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;

    fn token() -> UserToken {
        UserToken {
            access_token: "access-abc".to_string(),
            refresh_token: "refresh-xyz".to_string(),
            expires_at: 10_000,
            authorized_at: 1_000,
            scopes: vec!["user-top-read".to_string()],
        }
    }

    #[test]
    fn refresh_is_due_a_minute_before_expiry() {
        let token = token();
        assert!(!token.needs_refresh(10_000 - 61));
        assert!(token.needs_refresh(10_000 - 60));
        assert!(token.needs_refresh(20_000));
    }

    #[test]
    fn login_lasts_180_days_from_approval() {
        let token = token();
        assert_eq!(token.login_expires_at(), 1_000 + 180 * DAY);
        assert_eq!(token.login_days_left(1_000), 180);
        assert_eq!(token.login_days_left(1_000 + 10 * DAY + 5), 169);
        assert_eq!(token.login_days_left(1_000 + 500 * DAY), 0);
    }

    #[test]
    fn reports_scopes_that_were_not_granted() {
        let missing = token().missing_scopes(&["user-top-read", "playlist-modify-private"]);
        assert_eq!(missing, ["playlist-modify-private"]);
    }

    #[test]
    fn debug_output_hides_the_tokens() {
        let shown = format!("{:?}", token());
        assert!(!shown.contains("access-abc"), "{shown}");
        assert!(!shown.contains("refresh-xyz"), "{shown}");
    }

    #[test]
    fn saves_and_loads_the_same_token() {
        let folder = tempfile::tempdir().unwrap();
        // A folder that does not exist yet, to check that `save` creates it.
        let store = TokenStore::new(folder.path().join("nested").join("token.json"));

        assert_eq!(store.load().unwrap(), None);
        store.save(&token()).unwrap();
        assert_eq!(store.load().unwrap(), Some(token()));

        // Saving again replaces the file and leaves no temporary file behind.
        let mut newer = token();
        newer.access_token = "access-2".to_string();
        store.save(&newer).unwrap();
        assert_eq!(store.load().unwrap(), Some(newer));
        let files: Vec<_> = fs::read_dir(store.path().parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(files, ["token.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn token_file_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;

        let folder = tempfile::tempdir().unwrap();
        let store = TokenStore::new(folder.path().join("token.json"));
        store.save(&token()).unwrap();

        let mode = fs::metadata(store.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn clear_removes_the_login() {
        let folder = tempfile::tempdir().unwrap();
        let store = TokenStore::new(folder.path().join("token.json"));
        store.save(&token()).unwrap();

        assert!(store.clear().unwrap());
        assert!(!store.clear().unwrap());
        assert_eq!(store.load().unwrap(), None);
    }

    #[test]
    fn damaged_file_is_reported_with_the_way_out() {
        let folder = tempfile::tempdir().unwrap();
        let store = TokenStore::new(folder.path().join("token.json"));
        fs::write(store.path(), "{ not json").unwrap();

        let message = store.load().unwrap_err().to_string();
        assert!(message.contains("scaletta auth login"), "{message}");
    }
}
