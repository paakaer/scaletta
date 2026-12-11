use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Deserialize;
use url::Url;

use crate::config::SpotifyConfig;
use crate::error::{Error, Result};
use crate::http::new_agent;
use crate::token::{AppToken, UserToken};

/// Spotify's account service, which handles logins and hands out tokens.
pub const ACCOUNTS_URL: &str = "https://accounts.spotify.com";

/// Every permission scaletta asks for when the user logs in.
///
/// Spotify asks the user to approve each new permission, so one that is
/// added later means logging in again by hand. To avoid that, the login asks
/// up front for every permission a likely feature could use, not only for
/// [`USED_SCOPES`]: controlling playback (start the drive on a speaker),
/// saving to the library (follow a show the rotation found), reading
/// followed artists, and uploading playlist covers. Scopes that only reveal
/// the account's email or profile are left out: scaletta has no use for
/// them, and Spotify does not give them to personal apps anyway.
pub const SCOPES: &[&str] = &[
    "playlist-read-private",
    "playlist-read-collaborative",
    "playlist-modify-private",
    "playlist-modify-public",
    "user-top-read",
    SCOPE_RECENTLY_PLAYED,
    SCOPE_PLAYBACK_POSITION,
    SCOPE_LIBRARY,
    "user-library-modify",
    "user-follow-read",
    "user-read-playback-state",
    "user-read-currently-playing",
    "user-modify-playback-state",
    "ugc-image-upload",
];

/// The permissions today's features use. A login without one of these
/// works, but the feature that needs it is skipped or reduced, with a note.
pub const USED_SCOPES: &[&str] = &[
    "playlist-read-private",
    "playlist-modify-private",
    "playlist-modify-public",
    "user-top-read",
    SCOPE_RECENTLY_PLAYED,
    SCOPE_PLAYBACK_POSITION,
    SCOPE_LIBRARY,
];

/// Lets scaletta see which podcast episodes the user has finished.
pub const SCOPE_PLAYBACK_POSITION: &str = "user-read-playback-position";

/// Lets scaletta see the tracks the user played last.
pub const SCOPE_RECENTLY_PLAYED: &str = "user-read-recently-played";

/// Lets scaletta see the podcasts the user follows. Spotify has no narrower
/// permission: this one covers reading everything saved in the library.
pub const SCOPE_LIBRARY: &str = "user-library-read";

/// Talks to Spotify's account service on behalf of one developer app.
#[derive(Clone)]
pub struct Authenticator {
    agent: ureq::Agent,
    accounts_url: String,
    client_id: String,
    /// The ready-made `Authorization` header that identifies the app.
    basic_auth: String,
}

/// A successful answer from the token endpoint.
#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    /// Seconds from now until the access token stops working.
    expires_in: u64,
    refresh_token: Option<String>,
    /// The granted scopes, separated by spaces.
    scope: Option<String>,
}

/// An error answer from the token endpoint.
#[derive(Deserialize)]
struct TokenError {
    error: String,
    error_description: Option<String>,
}

impl Authenticator {
    pub fn new(spotify: &SpotifyConfig) -> Self {
        let pair = format!("{}:{}", spotify.client_id, spotify.client_secret);
        Authenticator {
            agent: new_agent(),
            accounts_url: ACCOUNTS_URL.to_string(),
            client_id: spotify.client_id.clone(),
            basic_auth: format!("Basic {}", BASE64.encode(pair)),
        }
    }

    /// Points at a different account service. Tests use this to stand in a
    /// local fake for Spotify.
    pub fn with_accounts_url(mut self, url: impl Into<String>) -> Self {
        self.accounts_url = url.into();
        self
    }

    pub(crate) fn agent(&self) -> &ureq::Agent {
        &self.agent
    }

    /// The page the user has to open to approve the login. Spotify sends the
    /// browser to `redirect_uri` afterwards, with `state` repeated back.
    pub fn authorize_url(
        &self,
        redirect_uri: &str,
        scopes: &[&str],
        state: &str,
    ) -> Result<String> {
        let url = Url::parse_with_params(
            &format!("{}/authorize", self.accounts_url),
            &[
                ("response_type", "code"),
                ("client_id", self.client_id.as_str()),
                ("scope", scopes.join(" ").as_str()),
                ("redirect_uri", redirect_uri),
                ("state", state),
            ],
        )
        .map_err(|error| Error::Config(format!("bad account service address: {error}")))?;
        Ok(url.into())
    }

    /// Finishes a browser login: trades the one-time `code` Spotify sent to
    /// the redirect address for tokens.
    pub fn exchange_code(&self, code: &str, redirect_uri: &str, now: u64) -> Result<UserToken> {
        let response = self.request_token(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
        ])?;
        let refresh_token = response.refresh_token.ok_or_else(|| {
            Error::Login("Spotify did not send a refresh token with the login".to_string())
        })?;
        Ok(UserToken {
            access_token: response.access_token,
            refresh_token,
            expires_at: now + response.expires_in,
            authorized_at: now,
            scopes: split_scopes(response.scope.as_deref()),
        })
    }

    /// Gets a new access token for a logged-in user.
    ///
    /// Spotify may send a new refresh token along; if it does, the old one
    /// stops working, so the caller must save the returned token.
    pub fn refresh(&self, token: &UserToken, now: u64) -> Result<UserToken> {
        let response = self
            .request_token(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", token.refresh_token.as_str()),
            ])
            .map_err(|error| match error {
                // The refresh token is no longer accepted: too old or revoked.
                Error::Auth { code, .. } if code == "invalid_grant" => Error::LoginExpired,
                other => other,
            })?;
        Ok(UserToken {
            access_token: response.access_token,
            refresh_token: response
                .refresh_token
                .unwrap_or_else(|| token.refresh_token.clone()),
            expires_at: now + response.expires_in,
            authorized_at: token.authorized_at,
            scopes: match response.scope {
                Some(scope) => split_scopes(Some(&scope)),
                None => token.scopes.clone(),
            },
        })
    }

    /// Gets a token for the app itself, with no user involved.
    pub fn app_token(&self, now: u64) -> Result<AppToken> {
        let response = self.request_token(&[("grant_type", "client_credentials")])?;
        Ok(AppToken {
            access_token: response.access_token,
            expires_at: now + response.expires_in,
        })
    }

    fn request_token(&self, form: &[(&str, &str)]) -> Result<TokenResponse> {
        let mut response = self
            .agent
            .post(format!("{}/api/token", self.accounts_url))
            .header("Authorization", &self.basic_auth)
            .send_form(form.iter().copied())?;

        let status = response.status();
        if status.is_success() {
            return Ok(response.body_mut().read_json()?);
        }

        let body = response.body_mut().read_to_string().unwrap_or_default();
        Err(match serde_json::from_str::<TokenError>(&body) {
            Ok(refusal) => Error::Auth {
                code: refusal.error,
                description: refusal.error_description.unwrap_or_default(),
            },
            Err(_) => Error::Api {
                status: status.as_u16(),
                message: body.trim().to_string(),
            },
        })
    }
}

fn split_scopes(scope: Option<&str>) -> Vec<String> {
    scope
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mockito::Matcher;

    pub(crate) fn spotify_config() -> SpotifyConfig {
        SpotifyConfig {
            client_id: "my-id".to_string(),
            client_secret: "my-secret".to_string(),
            redirect_uri: "http://127.0.0.1:8888/callback".to_string(),
            market: None,
        }
    }

    /// `Basic` followed by base64 of `my-id:my-secret`.
    pub(crate) const BASIC: &str = "Basic bXktaWQ6bXktc2VjcmV0";

    fn authenticator(server: &mockito::Server) -> Authenticator {
        Authenticator::new(&spotify_config()).with_accounts_url(server.url())
    }

    fn old_token() -> UserToken {
        UserToken {
            access_token: "old-access".to_string(),
            refresh_token: "old-refresh".to_string(),
            expires_at: 500,
            authorized_at: 100,
            scopes: vec!["user-top-read".to_string()],
        }
    }

    #[test]
    fn authorize_url_carries_everything_spotify_needs() {
        let auth = Authenticator::new(&spotify_config());
        let url = auth
            .authorize_url("http://127.0.0.1:8888/callback", &["a", "b"], "xyz")
            .unwrap();

        let url = Url::parse(&url).unwrap();
        assert_eq!(url.origin().ascii_serialization(), ACCOUNTS_URL);
        assert_eq!(url.path(), "/authorize");
        let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        let expected = [
            ("response_type", "code"),
            ("client_id", "my-id"),
            ("scope", "a b"),
            ("redirect_uri", "http://127.0.0.1:8888/callback"),
            ("state", "xyz"),
        ]
        .map(|(key, value)| (key.to_string(), value.to_string()));
        assert_eq!(pairs, expected);
    }

    #[test]
    fn exchanges_the_login_code_for_tokens() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/api/token")
            .match_header("authorization", BASIC)
            .match_body(Matcher::AllOf(vec![
                Matcher::UrlEncoded("grant_type".into(), "authorization_code".into()),
                Matcher::UrlEncoded("code".into(), "the-code".into()),
                Matcher::UrlEncoded(
                    "redirect_uri".into(),
                    "http://127.0.0.1:8888/callback".into(),
                ),
            ]))
            .with_body(
                r#"{"access_token":"A","token_type":"Bearer","expires_in":3600,
                    "refresh_token":"R","scope":"user-top-read playlist-read-private"}"#,
            )
            .create();

        let token = authenticator(&server)
            .exchange_code("the-code", "http://127.0.0.1:8888/callback", 1_000)
            .unwrap();

        mock.assert();
        assert_eq!(token.access_token, "A");
        assert_eq!(token.refresh_token, "R");
        assert_eq!(token.expires_at, 4_600);
        assert_eq!(token.authorized_at, 1_000);
        assert_eq!(token.scopes, ["user-top-read", "playlist-read-private"]);
    }

    #[test]
    fn refresh_keeps_the_old_refresh_token_when_none_is_sent() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/api/token")
            .match_header("authorization", BASIC)
            .match_body(Matcher::AllOf(vec![
                Matcher::UrlEncoded("grant_type".into(), "refresh_token".into()),
                Matcher::UrlEncoded("refresh_token".into(), "old-refresh".into()),
            ]))
            .with_body(r#"{"access_token":"new-access","expires_in":3600}"#)
            .create();

        let token = authenticator(&server).refresh(&old_token(), 2_000).unwrap();

        mock.assert();
        assert_eq!(token.access_token, "new-access");
        assert_eq!(token.refresh_token, "old-refresh");
        assert_eq!(token.expires_at, 5_600);
        // The 180-day clock keeps running from the original login.
        assert_eq!(token.authorized_at, 100);
        assert_eq!(token.scopes, ["user-top-read"]);
    }

    #[test]
    fn refresh_adopts_a_new_refresh_token() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/api/token")
            .with_body(
                r#"{"access_token":"new-access","expires_in":3600,"refresh_token":"new-refresh"}"#,
            )
            .create();

        let token = authenticator(&server).refresh(&old_token(), 2_000).unwrap();
        assert_eq!(token.refresh_token, "new-refresh");
    }

    #[test]
    fn a_rejected_refresh_token_means_logging_in_again() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/api/token")
            .with_status(400)
            .with_body(r#"{"error":"invalid_grant","error_description":"Invalid refresh token"}"#)
            .create();

        let error = authenticator(&server)
            .refresh(&old_token(), 2_000)
            .unwrap_err();
        assert!(matches!(error, Error::LoginExpired), "{error}");
    }

    #[test]
    fn other_refusals_keep_spotifys_explanation() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", "/api/token")
            .with_status(400)
            .with_body(r#"{"error":"invalid_client","error_description":"Invalid client secret"}"#)
            .create();

        let error = authenticator(&server).app_token(0).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Spotify refused the login request (invalid_client): Invalid client secret"
        );
    }

    #[test]
    fn gets_a_token_for_the_app_itself() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/api/token")
            .match_header("authorization", BASIC)
            .match_body(Matcher::UrlEncoded(
                "grant_type".into(),
                "client_credentials".into(),
            ))
            .with_body(r#"{"access_token":"app-access","token_type":"Bearer","expires_in":3600}"#)
            .create();

        let token = authenticator(&server).app_token(50).unwrap();

        mock.assert();
        assert_eq!(token.access_token, "app-access");
        assert_eq!(token.expires_at, 3_650);
    }
}
