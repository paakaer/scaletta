use std::time::Duration;

use anyhow::{Result, bail};
use clap::Subcommand;
use scaletta_core::{Authenticator, Config, Paths, SCOPES, TokenStore, UserToken, login, unix_now};

use crate::ui;

#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Log in to Spotify through the browser.
    Login {
        /// How long to wait for you to approve the login in the browser.
        #[arg(long, default_value_t = 300)]
        timeout_secs: u64,
    },

    /// Show whether you are logged in and for how much longer.
    Status {
        /// Count it as a failure when the login is missing, expired, or
        /// expires within this many days. With `--notify`, a scheduled
        /// check then warns you in time.
        #[arg(long, value_name = "DAYS")]
        fail_within: Option<u64>,
    },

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

            // The spinner starts once the link is on screen, and turns
            // while `login` waits for the browser.
            let mut waiting = None;
            let outcome = login(
                &auth,
                redirect_uri,
                SCOPES,
                Duration::from_secs(timeout_secs),
                |link| {
                    println!(
                        "Open this page in a browser on this computer and approve the request:"
                    );
                    println!();
                    println!("  {}", ui::link(link));
                    println!();
                    println!(
                        "{}",
                        ui::dim(format!(
                            "If Spotify shows an error about the redirect URI, add {redirect_uri}\n\
                             to your app in the Spotify developer dashboard and try again."
                        ))
                    );
                    waiting = Some(ui::spinner(format!(
                        "Waiting for you to finish there (up to {timeout_secs} seconds)..."
                    )));
                },
            );
            if let Some(spinner) = waiting {
                spinner.finish_and_clear();
            }
            let token = outcome?;
            store.save(&token)?;

            println!();
            println!(
                "{}",
                ui::success(&format!(
                    "Logged in. The login is saved in {}",
                    store.path().display()
                ))
            );
            println!(
                "Spotify will ask you to log in again in {} days.",
                token.login_days_left(unix_now())
            );
        }
        AuthCommand::Status { fail_within } => {
            let token = store.load()?;
            let now = unix_now();
            print!("{}", status(token.as_ref(), now));
            if let Some(days) = fail_within {
                if let Some(problem) = login_problem(token.as_ref(), now, days) {
                    bail!(problem);
                }
            }
        }
        AuthCommand::Logout => {
            if store.clear()? {
                println!(
                    "{}",
                    ui::success(&format!("Logged out. Removed {}", store.path().display()))
                );
            } else {
                println!("There was no saved login.");
            }
        }
    }
    Ok(())
}

/// Says what is wrong with the login if it is missing, over, or ends within
/// `days`. Returns `None` when it has longer than that to run.
fn login_problem(token: Option<&UserToken>, now: u64, days: u64) -> Option<String> {
    let Some(token) = token else {
        return Some("not logged in to Spotify; run `scaletta auth login`".to_string());
    };
    if now >= token.login_expires_at() {
        return Some("the Spotify login has expired; run `scaletta auth login`".to_string());
    }
    let left = token.login_days_left(now);
    (left <= days).then(|| {
        format!("the Spotify login ends in {left} days; run `scaletta auth login` before then")
    })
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
    fn a_login_with_time_left_is_no_problem() {
        let token = token(SCOPES);
        assert_eq!(login_problem(Some(&token), 30 * DAY, 7), None);
        // 172 days in, 8 days are left: still fine for a 7-day warning.
        assert_eq!(login_problem(Some(&token), 172 * DAY - 1, 7), None);
    }

    #[test]
    fn a_login_about_to_end_missing_or_over_is_a_problem() {
        let token = token(SCOPES);
        let soon = login_problem(Some(&token), 175 * DAY, 7).unwrap();
        assert!(soon.contains("ends in 5 days"), "{soon}");

        let over = login_problem(Some(&token), 200 * DAY, 7).unwrap();
        assert!(over.contains("has expired"), "{over}");

        let missing = login_problem(None, 0, 7).unwrap();
        assert!(missing.contains("not logged in"), "{missing}");
    }

    #[test]
    fn points_out_permissions_added_since_the_login() {
        let report = status(Some(&token(&["user-top-read"])), DAY);
        assert!(report.contains("playlist-modify-private"), "{report}");
        assert!(!report.contains("user-top-read"), "{report}");
    }
}
