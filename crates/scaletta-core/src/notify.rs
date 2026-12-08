//! Sending a short message to the user's phone or desktop.
//!
//! A scheduled run has nobody watching it. When it fails, this is how the
//! user finds out.

use std::fmt;

use serde::Deserialize;
use serde_json::json;

use crate::config::{Paths, load_section};
use crate::error::{Error, Result};
use crate::http::new_agent;

/// Where Telegram's bot API lives.
const TELEGRAM_API_URL: &str = "https://api.telegram.org";

/// The `[notify]` table of `config.toml`. Any combination of channels may
/// be set; a message goes to all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotifyConfig {
    /// The address of an ntfy topic, for example
    /// `https://ntfy.sh/a-name-only-you-know`.
    pub ntfy: Option<String>,
    pub telegram: Option<TelegramConfig>,
}

/// The `[notify.telegram]` table.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelegramConfig {
    /// The token BotFather gave for the bot. It is a secret.
    pub bot_token: String,
    /// The chat to write to: the number of your conversation with the bot.
    pub chat_id: String,
}

/// Written by hand so the bot token can never end up in a log or message.
impl fmt::Debug for TelegramConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TelegramConfig")
            .field("bot_token", &"<hidden>")
            .field("chat_id", &self.chat_id)
            .finish()
    }
}

/// Sends messages to the channels the user has set up.
pub struct Notifier {
    agent: ureq::Agent,
    settings: NotifyConfig,
    telegram_api_url: String,
}

impl Notifier {
    /// Reads the `[notify]` table. Returns `None` when there is none, or
    /// when it names no channel.
    ///
    /// Only that table is read, so alerts keep working when the rest of
    /// the file is what is broken.
    pub fn load(paths: &Paths) -> Result<Option<Self>> {
        let settings: Option<NotifyConfig> = load_section(paths, "notify")?;
        Ok(settings.and_then(Notifier::new))
    }

    /// Returns `None` when `settings` names no channel.
    pub fn new(settings: NotifyConfig) -> Option<Self> {
        if settings.ntfy.is_none() && settings.telegram.is_none() {
            return None;
        }
        Some(Notifier {
            agent: new_agent(),
            settings,
            telegram_api_url: TELEGRAM_API_URL.to_string(),
        })
    }

    /// Points at a different Telegram server. Tests use this to stand in a
    /// local fake.
    pub fn with_telegram_api_url(mut self, url: impl Into<String>) -> Self {
        self.telegram_api_url = url.into();
        self
    }

    /// The channels a message will go to, for telling the user.
    pub fn channels(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if self.settings.ntfy.is_some() {
            names.push("ntfy");
        }
        if self.settings.telegram.is_some() {
            names.push("Telegram");
        }
        names
    }

    /// Sends `title` and `message` to every channel.
    ///
    /// All channels are tried even if one fails, so one broken channel does
    /// not silence the others. The first failure is returned.
    pub fn send(&self, title: &str, message: &str) -> Result<()> {
        let mut first_failure = None;
        if let Some(topic) = &self.settings.ntfy {
            first_failure = first_failure.or(self.send_ntfy(topic, title, message).err());
        }
        if let Some(telegram) = &self.settings.telegram {
            first_failure = first_failure.or(self.send_telegram(telegram, title, message).err());
        }
        match first_failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// ntfy takes the message as the request body and the title as a header.
    fn send_ntfy(&self, topic: &str, title: &str, message: &str) -> Result<()> {
        let mut response = self
            .agent
            .post(topic)
            // HTTP headers carry plain ASCII only.
            .header("Title", ascii_only(title))
            .send(message)
            .map_err(|error| failure("ntfy", error.to_string()))?;

        if response.status().is_success() {
            return Ok(());
        }
        let status = response.status().as_u16();
        let body = response.body_mut().read_to_string().unwrap_or_default();
        Err(failure(
            "ntfy",
            format!("answered {status}: {}", short(&body)),
        ))
    }

    /// Telegram takes JSON, with the bot token as part of the address.
    fn send_telegram(&self, telegram: &TelegramConfig, title: &str, message: &str) -> Result<()> {
        let url = format!(
            "{}/bot{}/sendMessage",
            self.telegram_api_url, telegram.bot_token
        );
        let mut response = self
            .agent
            .post(&url)
            .send_json(json!({
                "chat_id": telegram.chat_id,
                "text": format!("{title}\n\n{message}"),
            }))
            // The address contains the token, so the transport error is not
            // passed on as it is; it may quote the address.
            .map_err(|error| failure("Telegram", describe_without_address(&error)))?;

        if response.status().is_success() {
            return Ok(());
        }
        let status = response.status().as_u16();
        let body = response.body_mut().read_to_string().unwrap_or_default();
        let reason = serde_json::from_str::<TelegramError>(&body)
            .map(|parsed| parsed.description)
            .unwrap_or_else(|_| short(&body));
        Err(failure("Telegram", format!("answered {status}: {reason}")))
    }
}

/// What Telegram sends back when it refuses a message.
#[derive(Deserialize)]
struct TelegramError {
    description: String,
}

fn failure(channel: &'static str, message: String) -> Error {
    Error::Notify { channel, message }
}

/// Replaces anything outside plain ASCII, which a header cannot carry.
fn ascii_only(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c
            } else {
                '?'
            }
        })
        .collect()
}

/// The start of a response body, enough to recognise the problem.
fn short(body: &str) -> String {
    body.trim().chars().take(200).collect()
}

/// A transport error in words that cannot contain the request address.
fn describe_without_address(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Timeout(_) => "the request timed out".to_string(),
        ureq::Error::HostNotFound => "the server's name could not be found".to_string(),
        ureq::Error::Io(io) => format!("network problem ({:?})", io.kind()),
        _ => "the request could not be sent".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mockito::Matcher;

    const TOKEN: &str = "12345:secret-token";

    fn telegram() -> TelegramConfig {
        TelegramConfig {
            bot_token: TOKEN.to_string(),
            chat_id: "777".to_string(),
        }
    }

    fn notifier(server: &mockito::Server, ntfy: bool, with_telegram: bool) -> Notifier {
        Notifier::new(NotifyConfig {
            ntfy: ntfy.then(|| format!("{}/my-topic", server.url())),
            telegram: with_telegram.then(telegram),
        })
        .unwrap()
        .with_telegram_api_url(server.url())
    }

    #[test]
    fn no_channels_means_no_notifier() {
        assert!(Notifier::new(NotifyConfig::default()).is_none());
    }

    #[test]
    fn ntfy_gets_the_message_as_body_and_the_title_as_header() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", "/my-topic")
            .match_header("title", "scaletta: caff? failed")
            .match_body("it went wrong — badly")
            .create();

        notifier(&server, true, false)
            .send("scaletta: caffè failed", "it went wrong — badly")
            .unwrap();

        mock.assert();
    }

    #[test]
    fn telegram_gets_title_and_message_as_one_text() {
        let mut server = mockito::Server::new();
        let mock = server
            .mock("POST", format!("/bot{TOKEN}/sendMessage").as_str())
            .match_body(Matcher::Json(json!({
                "chat_id": "777",
                "text": "the title\n\nthe message",
            })))
            .with_body(r#"{"ok":true,"result":{}}"#)
            .create();

        notifier(&server, false, true)
            .send("the title", "the message")
            .unwrap();

        mock.assert();
    }

    #[test]
    fn a_message_goes_to_every_channel() {
        let mut server = mockito::Server::new();
        let ntfy = server.mock("POST", "/my-topic").create();
        let telegram = server
            .mock("POST", Matcher::Regex("^/bot.*/sendMessage$".into()))
            .with_body(r#"{"ok":true}"#)
            .create();
        let notifier = notifier(&server, true, true);

        assert_eq!(notifier.channels(), ["ntfy", "Telegram"]);
        notifier.send("t", "m").unwrap();

        ntfy.assert();
        telegram.assert();
    }

    #[test]
    fn one_failing_channel_does_not_silence_the_other() {
        let mut server = mockito::Server::new();
        let ntfy = server
            .mock("POST", "/my-topic")
            .with_status(500)
            .with_body("server on fire")
            .create();
        let telegram = server
            .mock("POST", Matcher::Regex("^/bot.*/sendMessage$".into()))
            .with_body(r#"{"ok":true}"#)
            .create();

        let error = notifier(&server, true, true).send("t", "m").unwrap_err();

        ntfy.assert();
        telegram.assert();
        assert_eq!(
            error.to_string(),
            "could not send the notification through ntfy: answered 500: server on fire"
        );
    }

    #[test]
    fn telegrams_own_explanation_is_passed_on() {
        let mut server = mockito::Server::new();
        server
            .mock("POST", Matcher::Regex("^/bot.*/sendMessage$".into()))
            .with_status(400)
            .with_body(
                r#"{"ok":false,"error_code":400,"description":"Bad Request: chat not found"}"#,
            )
            .create();

        let error = notifier(&server, false, true).send("t", "m").unwrap_err();
        assert_eq!(
            error.to_string(),
            "could not send the notification through Telegram: answered 400: Bad Request: chat not found"
        );
    }

    #[test]
    fn the_bot_token_never_shows_up_in_errors_or_debug_output() {
        // Nothing listens on port 9 here, so the request itself fails.
        let unreachable = Notifier::new(NotifyConfig {
            ntfy: None,
            telegram: Some(telegram()),
        })
        .unwrap()
        .with_telegram_api_url("http://127.0.0.1:9");

        let error = unreachable.send("t", "m").unwrap_err();
        assert!(!error.to_string().contains(TOKEN), "{error}");
        assert!(!format!("{error:?}").contains(TOKEN), "{error:?}");
        assert!(!format!("{:?}", telegram()).contains(TOKEN));
    }

    #[test]
    fn misspelled_settings_are_reported() {
        let parsed: std::result::Result<NotifyConfig, _> = toml::from_str("ntfi = \"x\"");
        assert!(parsed.unwrap_err().to_string().contains("ntfi"));
    }
}
