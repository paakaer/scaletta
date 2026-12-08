use std::time::Duration;

use anyhow::Result;
use clap::Subcommand;
use scaletta_core::{Authenticator, Config, Paths, SCOPES, TokenStore, UserToken, login, unix_now};

#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Log in to Spotify through the browser.
    Login {
        /// How long to wait for you to approve the login in the browser.
        #[arg(long, default_value_t = 300)]
        timeout_secs: u64,
    },

    /// Show whether you are logged in and for how much longer.
    Status,

    /// Forget the saved login.
    Logout,
}

pub fn run(command: AuthCommand) -> Result<()> {
    let paths = Paths::locate()?;
    let store = TokenStore::new(paths.token_file());

    match command {
        AuthCommand::Login { timeout_secs } => {
            let config = Config::load(&paths)?;
            let auth = Authenticator::new(&config.spotify);
            let redirect_uri = &config.spotify.redirect_uri;

            let token = login(
                &auth,
                redirect_uri,
                SCOPES,
                Duration::from_secs(timeout_secs),
                |link| {
                    println!(
                        "Open this page in a browser on this computer and approve the request:"
                    );
                    println!();
                    println!("  {link}");
                    println!();
                    println!("Waiting for you to finish there (up to {timeout_secs} seconds)...");
                    println!(
                        "If Spotify shows an error about the redirect URI, add {redirect_uri}"
                    );
                    println!("to your app in the Spotify developer dashboard and try again.");
                },
            )?;
            store.save(&token)?;

            println!();
            println!(
                "Logged in. The login is saved in {}",
                store.path().display()
            );
            println!(
                "Spotify will ask you to log in again in {} days.",
                token.login_days_left(unix_now())
            );
        }
        AuthCommand::Status => print!("{}", status(store.load()?.as_ref(), unix_now())),
        AuthCommand::Logout => {
            if store.clear()? {
                println!("Logged out. Removed {}", store.path().display());
            } else {
                println!("There was no saved login.");
            }
        }
    }
    Ok(())
}

/// Describes the saved login in words.
fn status(token: Option<&UserToken>, now: u64) -> String {
    let Some(token) = token else {
        return "Not logged in. Run `scaletta auth login`.\n".to_string();
    };

    let days_left = token.login_days_left(now);
    if now >= token.login_expires_at() {
        return "The login has expired. Run `scaletta auth login`.\n".to_string();
    }

    let mut report =
        format!("Logged in. Spotify will ask you to log in again in {days_left} days.\n");
    if days_left <= 14 {
        report.push_str("That is soon: run `scaletta auth login` whenever it suits you.\n");
    }

    let missing = token.missing_scopes(SCOPES);
    if !missing.is_empty() {
        report.push_str(&format!(
            "This login lacks permissions scaletta now uses ({}). \
             Run `scaletta auth login` to grant them.\n",
            missing.join(", ")
        ));
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;

    fn token(scopes: &[&str]) -> UserToken {
        UserToken {
            access_token: "a".to_string(),
            refresh_token: "r".to_string(),
            expires_at: 0,
            authorized_at: 0,
            scopes: scopes.iter().map(|scope| scope.to_string()).collect(),
        }
    }

    #[test]
    fn says_so_when_nobody_is_logged_in() {
        assert_eq!(
            status(None, 0),
            "Not logged in. Run `scaletta auth login`.\n"
        );
    }

    #[test]
    fn counts_down_the_days_until_the_next_browser_login() {
        let report = status(Some(&token(SCOPES)), 30 * DAY);
        assert_eq!(
            report,
            "Logged in. Spotify will ask you to log in again in 150 days.\n"
        );
    }

    #[test]
    fn warns_when_the_login_is_about_to_run_out() {
        let report = status(Some(&token(SCOPES)), 170 * DAY);
        assert!(report.contains("in 10 days"), "{report}");
        assert!(report.contains("That is soon"), "{report}");
    }

    #[test]
    fn an_expired_login_is_not_reported_as_logged_in() {
        let report = status(Some(&token(SCOPES)), 180 * DAY);
        assert_eq!(
            report,
            "The login has expired. Run `scaletta auth login`.\n"
        );
    }

    #[test]
    fn points_out_permissions_added_since_the_login() {
        let report = status(Some(&token(&["user-top-read"])), DAY);
        assert!(report.contains("playlist-modify-private"), "{report}");
        assert!(!report.contains("user-top-read"), "{report}");
    }
}
